//! One task given to three models at once, each in its own worktree. The user picks what to keep.

use super::kit::{self, Actor, Edit, HOME, Question, Story, change};
use super::{Beat, Id, Millis, Scenario, Seed};

pub const SCENARIO: Option<Scenario> = Some(Scenario {
    id: "race",
    title: "Three models, one task",
    about: "A lead gives the same task to three models, each in its own folder. It compares the results and asks which one to keep.",
    seed,
    script,
    reply,
});

const CHECK: &str = "bun test test/http/bookings-api.spec.ts --rerun-each 20";
const FOLDERS: [&str; 3] = [r"C:\work\harbor-race-1", r"C:\work\harbor-race-2", r"C:\work\harbor-race-3"];
const TASK: &str = "Two people who join the waitlist in the same second swap places between page loads. Give the waitlist a fixed order. Work only in this folder. When you are done, run bun test test/http/bookings-api.spec.ts --rerun-each 20 and report what it says, also when it fails.";
const WAITLIST: &str = "11 export function waitlist(berthId: string) {\n12   return db.query(\"select * from waitlist where berth_id = $1 order by joined_at\", [berthId]);\n13 }";

fn in_code() -> Edit {
    change(
        "src/bookings/waitlist.ts",
        11,
        &[
            "-export function waitlist(berthId: string) {",
            "-  return db.query(\"select * from waitlist where berth_id = $1 order by joined_at\", [berthId]);",
            "+export async function waitlist(berthId: string) {",
            "+  const rows = await db.query(\"select * from waitlist where berth_id = $1\", [berthId]);",
            "+  return rows.sort((a, b) => a.joinedAt - b.joinedAt || compareIds(a.id, b.id));",
            " }",
        ],
    )
}

fn column() -> Edit {
    change(
        "src/db/migrations.ts",
        92,
        &[
            "   \"create index holds_expires_at on holds (expires_at)\",",
            "+  \"alter table waitlist add column position integer not null default 0\",",
            " ];",
        ],
    )
}

fn position() -> Edit {
    let mut edit = change(
        "src/bookings/waitlist.ts",
        11,
        &[
            " export function waitlist(berthId: string) {",
            "-  return db.query(\"select * from waitlist where berth_id = $1 order by joined_at\", [berthId]);",
            "+  return db.query(\"select * from waitlist where berth_id = $1 order by position\", [berthId]);",
            " }",
        ],
    );
    let join = change(
        "src/bookings/waitlist.ts",
        31,
        &[
            " export function joinWaitlist(berthId: string, userId: string) {",
            "-  return db.query(\"insert into waitlist (berth_id, user_id) values ($1, $2)\", [berthId, userId]);",
            "+  return db.query(\"insert into waitlist (berth_id, user_id, position) select $1, $2, coalesce(max(position), 0) + 1 from waitlist where berth_id = $1\", [berthId, userId]);",
            " }",
        ],
    );
    edit.hunks.extend(join.hunks);
    edit
}

fn in_query() -> Edit {
    change(
        "src/bookings/waitlist.ts",
        11,
        &[
            " export function waitlist(berthId: string) {",
            "-  return db.query(\"select * from waitlist where berth_id = $1 order by joined_at\", [berthId]);",
            "+  return db.query(\"select * from waitlist where berth_id = $1 order by joined_at, id\", [berthId]);",
            " }",
        ],
    )
}

fn story(now: Millis) -> Story {
    let mut s = Story::new(now, "race");
    let mut lead = s.actor("lead", "orchestrator", kit::muse("high"), HOME);
    let mut one = s.actor("one", "coder", kit::kimi(), FOLDERS[0]);
    let mut two = s.actor("two", "coder", kit::muse("medium"), FOLDERS[1]);
    let mut three = s.actor("three", "coder", kit::deepseek(), FOLDERS[2]);

    lead.open(&mut s, 0, "Three models, one task", None);
    lead.asked(
        &mut s,
        "The waitlist test fails about one run in three. Two people who join in the same second swap places. Give the fix to three models at once and let me pick the one to keep.",
    );
    lead.step(&mut s);
    lead.think(
        &mut s,
        "I should look at the code and the test first, so that all three get the same clear task and the same check.",
    );
    lead.read(&mut s, "src/bookings/waitlist.ts", 74, WAITLIST, 4_000);
    lead.read(
        &mut s,
        "test/http/bookings-api.spec.ts",
        210,
        "88 test(\"the waitlist keeps its order\", async () => {\n89   await Promise.all([join(\"ana\"), join(\"ben\")]);\n90   expect(await order()).toEqual(await order());",
        5_000,
    );
    lead.shell(&mut s, CHECK, "174 pass\n6 fail\nthe waitlist keeps its order: 6 of 20 runs failed", 1, 9_000);
    lead.wait(5_000);
    lead.step(&mut s);
    lead.say(
        &mut s,
        "I can see the problem. The list is sorted by the time someone joined, and nothing decides who comes first when two times are equal.\n\nI am making three copies of the project, so the models cannot get in each other's way. All three get the same task, and the same test decides if it works: it runs 20 times in a row.",
    );
    let copies: Vec<_> = FOLDERS
        .iter()
        .enumerate()
        .map(|(ix, folder)| format!("git worktree add {folder} -b race/waitlist-{}", ix + 1))
        .collect();
    lead.shell(
        &mut s,
        &copies.join(" && "),
        "Preparing worktree (new branch 'race/waitlist-1')\nPreparing worktree (new branch 'race/waitlist-2')\nPreparing worktree (new branch 'race/waitlist-3')",
        0,
        4_000,
    );
    lead.step(&mut s);
    let first = lead.delegate(&mut s, &mut one, "Try 1 with Kimi K2.5", TASK);
    let second = lead.delegate(&mut s, &mut two, "Try 2 with Muse Ember 1.1", TASK);
    let third = lead.delegate(&mut s, &mut three, "Try 3 with DeepSeek V4.1 Flash", TASK);
    s.opens(three.at + 2_600);

    try_one(&mut s, &mut one);
    try_two(&mut s, &mut two);
    try_three(&mut s, &mut three);
    lead.collect(&mut s, third, &three);
    lead.collect(&mut s, first, &one);
    lead.collect(&mut s, second, &two);

    lead.step(&mut s);
    lead.think(
        &mut s,
        "Try 1 and try 3 pass all 20 runs. Try 2 does not. The two that pass differ in where the order is decided, and that is a choice for the user.",
    );
    lead.shell(
        &mut s,
        "git diff --stat main race/waitlist-1 && git diff --stat main race/waitlist-3",
        " src/bookings/waitlist.ts | 5 +++--\n src/bookings/waitlist.ts | 2 +-",
        0,
        900,
    );
    lead.say(
        &mut s,
        "All three are done.\n\n| Try | Idea | Test, 20 runs | Change |\n| --- | --- | --- | --- |\n| 1 | Sort in the code, by time and then by id | All pass | 1 file, 5 lines |\n| 2 | Save a place number for each person | 3 runs fail | 2 files, 5 lines |\n| 3 | Sort in the database, by time and then by id | All pass | 1 file, 2 lines |\n\nTry 2 gave two people the same number when they joined at once. That is how this one try went. A second try could go another way, so do not read it as a score for the model.",
    );
    let question = Question {
        title: "Which try should I merge?",
        text: "Which try do you want to keep?",
        about: "Try 1 and try 3 both pass the test. Try 1 sorts in the code. Try 3 lets the database sort.",
        options: &[
            ("try-1", "Try 1", "Sorts in the code. Works the same with any database."),
            ("try-3", "Try 3", "Sorts in the query. The smaller change."),
            ("none", "None of them", "Leave the project as it is."),
        ],
        picked: "try-3",
    };
    s.question(&mut lead, &question, 15_000);

    lead.step(&mut s);
    lead.say(&mut s, "You picked try 3. I will bring it into the project and run the test there once more.");
    lead.shell(
        &mut s,
        "git merge --squash race/waitlist-3",
        "Updating 4be1c07..a93d2f5\nFast-forward\nSquash commit -- not updating HEAD\n src/bookings/waitlist.ts | 2 +-\n 1 file changed, 1 insertion(+), 1 deletion(-)",
        0,
        1_000,
    );
    lead.shell(&mut s, CHECK, "180 pass\n0 fail\nRan 180 tests in 3.1s", 0, 3_000);
    lead.shell(&mut s, &FOLDERS.map(|folder| format!("git worktree remove {folder}")).join(" && "), "", 0, 900);
    lead.step(&mut s);
    lead.say(
        &mut s,
        "Try 3 is in your project, and the test passes 20 times in a row. People who join in the same second now keep a fixed order.\n\nThe change is one line in `src/bookings/waitlist.ts`. It is not committed yet, so you can still look at it under Review. The three copies are gone. Their branches, `race/waitlist-1` to `race/waitlist-3`, are still there if you change your mind.",
    );
    lead.finish(&mut s);
    s
}

fn try_one(s: &mut Story, one: &mut Actor) {
    one.wait(300);
    one.step(s);
    one.read(s, "src/bookings/waitlist.ts", 74, WAITLIST, 900);
    one.grep(s, "waitlist\\(", "src", "src/bookings/booking-service.ts:71\nsrc/admin/booking-management.ts:40", 900);
    one.read(s, "src/admin/booking-management.ts", 132, "40 const queue = await waitlist(berth.id);", 900);
    one.step(s);
    one.think(
        s,
        "Both callers already wait for the result, so the function may sort the rows itself before it returns them.",
    );
    one.say(s, "I will sort the rows after loading them: first by time, then by id. An id never changes, so the order stays the same.");
    one.read(s, "src/lib/ids.ts", 31, "14 export function compareIds(a: string, b: string) {", 700);
    one.edit(s, &in_code(), 1_200);
    one.step(s);
    one.shell(s, "bun run typecheck", "No errors in 131 files.", 0, 2_100);
    one.shell(s, CHECK, "180 pass\n0 fail\nRan 180 tests in 3.4s", 0, 3_400);
    commit(s, one, "Sort the waitlist by time and id");
    one.step(s);
    one.say(
        s,
        "Done. The waitlist is sorted by join time and then by id, in `src/bookings/waitlist.ts`. All 20 runs of the test pass.",
    );
    one.finish(s);
}

fn try_two(s: &mut Story, two: &mut Actor) {
    two.wait(500);
    two.step(s);
    two.read(s, "src/bookings/waitlist.ts", 74, WAITLIST, 1_000);
    two.read(
        s,
        "src/db/migrations.ts",
        96,
        "92   \"create index holds_expires_at on holds (expires_at)\",\n93 ];",
        1_000,
    );
    two.step(s);
    two.think(s, "A saved place number would make the order plain to see in the data. It needs one new column.");
    two.say(s, "I will give every person on the waitlist a place number when they join, and sort by that.");
    two.edit(s, &column(), 1_200);
    two.edit(s, &position(), 1_200);
    two.step(s);
    two.shell(s, "bun run typecheck", "No errors in 131 files.", 0, 2_300);
    two.shell(s, CHECK, "177 pass\n3 fail\nthe waitlist keeps its order: 3 of 20 runs failed", 1, 3_500);
    two.step(s);
    two.think(s, "When two people join at once, both read the same highest number and both get the next one. The list then has two people in one place.");
    two.read(
        s,
        "src/db/transaction.ts",
        44,
        "9 export async function transaction<T>(work: (tx: Tx) => Promise<T>) {",
        900,
    );
    commit(s, two, "Try place numbers on the waitlist");
    two.step(s);
    two.say(
        s,
        "The test still fails in 3 of 20 runs. Two people who join at the same moment can get the same place number. To fix that, the number has to be handed out under a lock, which is a larger change than this task asked for. I stopped here so you can decide.",
    );
    two.finish(s);
}

fn try_three(s: &mut Story, three: &mut Actor) {
    three.wait(100);
    three.step(s);
    three.read(s, "src/bookings/waitlist.ts", 74, WAITLIST, 800);
    three.read(
        s,
        "src/db/schema.ts",
        188,
        "101 waitlist: { id: text().primaryKey(), berthId: text(), joinedAt: timestamp() },",
        900,
    );
    three.step(s);
    three.think(s, "The table has an id that never changes. The query can use it to settle a tie.");
    three.say(s, "The query can settle the tie by itself. I will add the id as a second thing to sort by.");
    three.edit(s, &in_query(), 1_100);
    three.shell(s, CHECK, "180 pass\n0 fail\nRan 180 tests in 3.0s", 0, 3_200);
    commit(s, three, "Settle ties in the waitlist query");
    three.step(s);
    three.say(s, "Done. The query in `src/bookings/waitlist.ts` now sorts by join time and then by id. All 20 runs of the test pass.");
    three.finish(s);
}

fn commit(s: &mut Story, coder: &mut Actor, message: &str) {
    coder.shell(s, &format!("git commit -am \"{message}\""), &format!("[race] {message}"), 0, 500);
}

fn seed(now: Millis) -> Seed {
    kit::seed(
        now,
        story(now).split(),
        &[
            "ses_other_availability",
            "ses_other_search",
            "ses_other_search_scout",
            "ses_other_search_coder",
            "ses_other_map",
        ],
        vec![in_query().diff()],
    )
}

fn script(now: Millis) -> Vec<Beat> {
    story(now).split().beats
}

fn reply(session: &Id, text: &str, now: Millis) -> Vec<Beat> {
    kit::reply(story(now), session, text, now)
}
