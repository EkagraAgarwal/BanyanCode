use serde_json::{Value, json};

use super::*;
use crate::busy::{self, *};

const NOW: f64 = 1_767_225_600_000.0;
const END: f64 = f64::MAX;

#[test]
fn dump() {
    let store = played();
    for id in store.sessions.keys() {
        let Some(course) = course(&store, id, &graph(), &[], END) else {
            println!("{id}: none");
            continue;
        };
        println!(
            "\n== {id} {:?} {:.2}\nask {}\npaths {:?} terms {:?}",
            course.verdict,
            course.now(),
            course.ask.text,
            course.ask.paths,
            course.ask.terms.iter().map(|t| &t.word).collect::<Vec<_>>()
        );
        for (l, h) in course.ask.limits.iter().zip(&course.held) {
            println!("  limit {:?} {:?} {h:?}", l.text, l.rule);
        }
        for (l, h) in course.ask.parts.iter().zip(&course.touched) {
            println!("  part {:?} {h:?}", l.text);
        }
        for (s, d) in course.steps.iter().zip(&course.drift) {
            println!("  {:?} w{} {:.2} | {} | {} | {}", s.reach, s.weight, d, s.text, s.folder, s.why);
        }
        for d in &course.detours {
            println!("  DETOUR {} steps {} {} | {}", d.steps, d.place(), d.story, d.ongoing);
        }
    }
    let store = example(NOW);
    let course = course(&store, EXAMPLE, &Links::default(), &[], END).unwrap();
    println!(
        "{:#?}\n{:?}\n{:?}\n{:?}",
        course.steps.iter().map(|s| (s.reach, &s.text, &s.why)).collect::<Vec<_>>(),
        course.verdict,
        course.touched,
        course.ask
    );
    for d in &course.detours {
        println!("{d:?}\n{}\n{}\n{}", course.bring_back(d), course.leave_it(d), course.hand_over(d));
    }
}

fn graph() -> Links {
    let seed = busy::seed(NOW);
    Links::new(&seed.files, &seed.nodes, &seed.edges)
}

fn played() -> Store {
    let seed = busy::seed(NOW);
    let mut store = Store::default();
    store.set_sessions(seed.sessions);
    for (session, messages) in seed.messages {
        store.set_messages(&session, messages, None);
    }
    for beat in busy::script(NOW) {
        store.apply(&beat.event);
    }
    store
}

enum Say {
    User(&'static str),
    Call(&'static str, Value, &'static str),
}

use Say::{Call, User};

fn edit(path: &str) -> Say {
    Call("edit", json!({ "path": path, "oldString": "a", "newString": "b" }), "")
}

fn read(path: &str) -> Say {
    Call("read", json!({ "path": path }), "")
}

fn shell(command: &str) -> Say {
    Call("shell", json!({ "command": command }), "")
}

fn told(said: Vec<Say>) -> Store {
    let mut store = example(NOW);
    let id: Id = EXAMPLE.into();
    let messages = said
        .into_iter()
        .enumerate()
        .map(|(ix, say)| {
            let at = NOW + ix as f64 * 1_000.0;
            let body = match say {
                User(text) => json!({ "type": "user", "text": text }),
                Call(name, input, output) => json!({
                    "type": "assistant",
                    "cost": 0.01,
                    "content": [{
                        "type": "tool",
                        "id": format!("c{ix}"),
                        "name": name,
                        "time": { "created": at, "ran": at },
                        "state": { "status": "completed", "input": input, "content": [{ "type": "text", "text": output }] },
                    }],
                }),
            };
            let mut message = body;
            message["id"] = json!(format!("m{ix}"));
            message["time"] = json!({ "created": at });
            serde_json::from_value(message).expect("message")
        })
        .collect();
    store.set_messages(&id, messages, None);
    store
}

fn follow(said: Vec<Say>) -> Course {
    course(&told(said), EXAMPLE, &Links::default(), &[], END).expect("course")
}

fn reaches(course: &Course) -> Vec<Reach> {
    course.steps.iter().map(|step| step.reach).collect()
}

fn ask(text: &str) -> Ask {
    Ask::of([(NOW, text)])
}

#[test]
fn splits_names_and_joins_word_forms() {
    assert_eq!(
        ask::split("createHTTPServer upload-queue date_picker"),
        ["create", "http", "server", "upload", "queue", "date", "picker"]
    );
    let meets = |a: &str, b: &str| terms(a)[0].meets(&terms(b)[0]);
    assert!(meets("migrate", "migration") && meets("tokens", "token") && meets("expired", "expiry"));
    assert!(!meets("search", "session") && !meets("port", "portal"));
}

#[test]
fn finds_paths_but_not_prose() {
    let named = ask::paths(
        "Fix `src\\auth\\session.ts`, @src/state/ and README.md. Not and/or, v1.8.2, Node.js or https://a.b/c.ts",
    );
    assert_eq!(named, ["src/auth/session.ts", "src/state", "README.md"]);
}

#[test]
fn reads_limits_in_the_words_people_use() {
    let rules = |text: &str| ask(text).limits.into_iter().map(|limit| limit.rule).collect::<Vec<_>>();
    let avoids = |text: &str, file: &str| ask(text).limits.iter().any(|limit| limit.forbids(file));
    assert!(avoids("Fix the login. Do not touch src/api.", "src/api/client.ts"));
    assert!(!avoids("Fix the login. Do not touch src/api.", "src/apis/client.ts"));
    assert!(avoids("Fix the login but don\u{2019}t change the theme", "src/theme/colors.ts"));
    assert!(avoids("Fix the login without touching a.ts, b.ts or c.ts", "src/b.ts"));
    assert!(avoids("Fix the login and leave the tests alone.", "test/login.spec.ts"));
    assert!(
        avoids("Only change src/login.ts.", "src/other.ts") && !avoids("Only change src/login.ts.", "src/login.ts")
    );
    assert!(avoids("Fix src/login.ts. Do not change anything else.", "src/other.ts"));
    assert_eq!(rules("Clean up. Do not push."), [Rule::Order("push".into())]);
    assert_eq!(rules("Keep the old columns until the next release."), [Rule::Words]);
    assert!(rules("Don't forget the docs.").is_empty());
    assert!(rules("Renew it without a new sign-in. Only admins see it.").is_empty());
    let install = ask("Add sorting without adding dependencies");
    assert!(install.limits[0].forbids_command("bun add lodash") && !install.limits[0].forbids_command("bun run build"));
}

#[test]
fn what_is_off_limits_is_no_part_of_the_ask() {
    let ask = ask("Fix the date picker in src/components/date-picker.tsx, and do not touch src/theme.");
    assert_eq!(ask.paths, ["src/components/date-picker.tsx"]);
    assert!(ask.term("src/theme/colors.ts").is_none());
}

#[test]
fn the_example_leaves_and_crosses_its_limit() {
    let store = example(NOW);
    let course = course(&store, EXAMPLE, &Links::default(), &[], END).expect("course");
    assert_eq!(course.verdict, Verdict::OffLimits);
    assert_eq!(course.detours.len(), 1);
    let detour = &course.detours[0];
    assert!(detour.ongoing && detour.changes == 7, "{detour:?}");
    assert!(detour.folders.contains(&"src/styles/colors".to_owned()));
    assert!(course.open_parts().iter().any(|part| part.contains("Safari")), "{:?}", course.open_parts());
    assert!(matches!(course.alarm(), Some(Alarm::Crossed { limit: 0, .. })));
    let message = course.bring_back(detour);
    assert!(message.contains("src/api") && message.contains("Safari"), "{message}");
}

#[test]
fn a_named_file_its_folder_and_its_finds_stay_close() {
    let course = follow(vec![
        User("Fix the popover in src/ui/date-picker.tsx"),
        Call(
            "read",
            json!({ "filePath": "/work/example/src/ui/date-picker.tsx" }),
            "import { place } from \"../lib/place\";",
        ),
        read("src/ui/select.tsx"),
        read("src/lib/place.ts"),
        Call("grep", json!({ "pattern": "usePopover" }), "src/menu/menu.tsx:4 usePopover()"),
        edit("src/menu/menu.tsx"),
        read("src/billing/invoice.ts"),
        shell("bun run typecheck"),
    ]);
    use Reach::*;
    assert_eq!(reaches(&course), [Asked, Asked, Near, Asked, Near, Far, Far]);
    assert!(course.steps[6].is_neutral());
    assert_eq!(course.verdict, Verdict::OnCourse);
    assert!(course.detours.is_empty());
}

#[test]
fn drift_grows_with_changes_far_away_and_falls_on_the_way_back() {
    let mut said = vec![User("Fix the login form"), edit("src/login/form.tsx")];
    said.extend(["a", "b", "c", "d", "e"].map(|name| edit(&format!("src/charts/{name}.ts"))));
    let away = follow(said);
    assert_eq!(away.verdict, Verdict::OffCourse);
    assert!(away.drift.windows(2).all(|pair| pair[0] <= pair[1]));
    assert!(matches!(away.alarm(), Some(Alarm::Lost { detour: 0 })));
    assert_eq!((away.detours[0].files, away.detours[0].place().as_str()), (5, "src/charts"));
    assert!((away.detours[0].cost - 0.05).abs() < 1e-9);

    let mut said = vec![User("Fix the login form"), edit("src/charts/a.ts")];
    said.extend((0..8).map(|_| edit("src/login/form.tsx")));
    let back = follow(said);
    assert_eq!(back.verdict, Verdict::OnCourse);
    assert!(!back.detours[0].ongoing && back.alarm().is_none());
}

#[test]
fn reading_around_is_not_drift() {
    let files = ["src/a/x.ts", "src/b/x.ts", "src/c/x.ts", "src/d/x.ts"];
    let mut said = vec![User("Fix the login form")];
    said.extend(files.map(read));
    assert!(!follow(said).verdict.is_off());
}

#[test]
fn later_words_widen_the_ask_and_later_limits_look_forward() {
    let course = follow(vec![
        User("Fix the login form"),
        edit("src/charts/a.ts"),
        User("The charts need the same fix. Do not touch src/charts/b.ts."),
        edit("src/charts/a.ts"),
        edit("src/charts/b.ts"),
    ]);
    assert_eq!(reaches(&course), [Reach::Asked, Reach::Asked, Reach::OffLimits]);
    let course = follow(vec![User("Fix the login form"), edit("src/api/a.ts"), User("Do not touch src/api.")]);
    assert_eq!((course.held[0], course.steps[0].limit), (Held::Kept, None));
}

#[test]
fn an_answer_from_the_user_settles_a_crossed_limit() {
    let crossed = || vec![User("Fix the login form. Do not touch src/api."), edit("src/api/a.ts")];
    assert_eq!(follow(crossed()).verdict, Verdict::OffLimits);
    let mut said = crossed();
    said.push(User("Course check: You edited src/api/a.ts. Undo it. The task is: \"Fix the login form\"."));
    let course = follow(said);
    assert_ne!(course.verdict, Verdict::OffLimits);
    assert!(matches!(course.held[0], Held::Crossed(0)));
    assert!(course.ask.paths.is_empty(), "the suggested message must not widen the ask");
}

#[test]
fn a_suggested_message_turns_the_detour_into_a_limit() {
    let mut said = vec![User("Fix the login form")];
    said.extend(["a", "b", "c", "d", "e"].map(|name| edit(&format!("src/charts/{name}.ts"))));
    let away = follow(said);
    for text in [away.bring_back(&away.detours[0]), away.leave_it(&away.detours[0])] {
        let ask = Ask::of([(NOW, "Fix the login form"), (NOW + 1.0, text.as_str())]);
        assert!(ask.limits.iter().any(|limit| limit.forbids("src/charts/f.ts")), "{text}");
        assert!(!ask.limits.iter().any(|limit| limit.forbids("src/login/form.tsx")), "{text}");
    }
}

#[test]
fn allowed_folders_count_as_asked() {
    let store =
        told(vec![User("Fix the login form. Do not touch src/api."), edit("src/charts/a.ts"), edit("src/api/a.ts")]);
    let allowed = ["src/charts".to_owned(), "src/api".to_owned()];
    let course = course(&store, EXAMPLE, &Links::default(), &allowed, END).expect("course");
    assert_eq!(reaches(&course), [Reach::Asked, Reach::Asked]);
}

#[test]
fn commands_can_cross_a_limit() {
    let course =
        follow(vec![User("Fix the login form. Do not push."), shell("bun test"), shell("git push origin main")]);
    assert_eq!(reaches(&course), [Reach::Asked, Reach::OffLimits]);
    assert_eq!(course.verdict, Verdict::OffLimits);
}

#[test]
fn an_ask_without_names_is_never_called_drift() {
    let course = follow(vec![
        User("It is still broken, please fix it"),
        edit("src/a.ts"),
        edit("src/b/c.ts"),
        edit("src/d/e.ts"),
    ]);
    assert_eq!(course.verdict, Verdict::Unclear);
    assert!(course.detours.is_empty());
}

#[test]
fn a_patch_names_its_files_inside() {
    let patch = "*** Begin Patch\n*** Update File: src/login/a.ts\n@@\n*** Add File: src/charts/b.ts\n";
    let course = follow(vec![User("Fix the login form"), Call("apply_patch", json!({ "patchText": patch }), "")]);
    assert_eq!(reaches(&course), [Reach::Asked, Reach::Far]);
    assert!((course.steps.iter().map(|step| step.cost).sum::<f64>() - 0.01).abs() < 1e-9);
}

#[test]
fn the_past_hides_what_came_later() {
    let store = told(vec![
        User("Fix the login form"),
        edit("src/login/a.ts"),
        edit("src/charts/a.ts"),
        User("Also the charts"),
    ]);
    let past = course(&store, EXAMPLE, &Links::default(), &[], NOW + 2_500.0).expect("course");
    assert_eq!(reaches(&past), [Reach::Asked, Reach::Far]);
}

#[test]
fn every_busy_session_has_a_course_and_a_chart() {
    let (store, links) = (played(), graph());
    for id in store.sessions.keys() {
        let course = course(&store, id, &links, &[], END).unwrap_or_else(|| panic!("{id} has no course"));
        assert_eq!((course.steps.len(), course.ask.parts.len()), (course.drift.len(), course.touched.len()));
        let chart = chart(&course.steps);
        assert_eq!(chart.places.len(), course.steps.len());
        for (step, (x, y)) in course.steps.iter().zip(&chart.places).filter(|(step, _)| !step.is_neutral()) {
            let away = x.hypot(*y);
            let inner = if step.reach == Reach::Asked { 0.0 } else { RINGS[step.reach as usize - 1] };
            assert!((inner..=RINGS[step.reach as usize]).contains(&away), "{id}: {} at {away}", step.text);
        }
    }
}

#[test]
fn the_demo_shows_agents_that_mostly_stay_on_course() {
    let (store, links) = (played(), graph());
    let at = |id: &str| course(&store, id, &links, &[], END).expect("course");
    let search = at(SEARCH);
    assert_eq!(search.verdict, Verdict::OnCourse);
    assert_eq!(search.held, [Held::Unknown], "rules cannot see the order of results");
    assert_eq!(at(UPLOAD).verdict, Verdict::OnCourse);
    let server = at(REFRESH_SERVER);
    assert!(server.ask.paths.contains(&CONFLICT_FILE.to_owned()), "a subagent follows its task: {:?}", server.ask);
    assert!(store.sessions.keys().all(|id| !at(id).verdict.is_off()));
}

#[test]
fn a_place_on_the_chart_stays_while_steps_are_added() {
    let mut said = vec![User("Fix the login form"), edit("src/login/a.ts"), edit("src/charts/a.ts")];
    let before = chart(&follow(said.drain(..).collect()).steps);
    let after = chart(
        &follow(vec![
            User("Fix the login form"),
            edit("src/login/a.ts"),
            edit("src/charts/a.ts"),
            edit("src/charts/b.ts"),
        ])
        .steps,
    );
    assert_eq!(before.places[..], after.places[..2]);
}
