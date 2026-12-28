//! What the agents of the `--busy` demo say when asked, since no model is there to answer.

use serde_json::json;

use crate::busy::*;
use crate::demo::{Beat, Builder, StepEnd, execution, step_ended, step_started, step_streamed, text_stream, tokens};
use crate::model::*;
use crate::store::Store;

/// Doing, in the way, next, least sure.
const LINES: &[(&str, [&str; 4])] = &[
    (
        REFRESH,
        [
            "Leading three agents on refresh tokens. I am checking who else reads the session cookie.",
            "Nothing",
            "Merge the server and client side, then run the whole test suite",
            "Whether old cookies keep working after the switch",
        ],
    ),
    (
        REFRESH_SERVER,
        [
            "Rotating refresh tokens in src/auth/tokens.ts and shortening the session cookie",
            "Nothing",
            "src/auth/session.ts, then src/auth/password-login.ts",
            "What should happen when an old refresh token is used twice",
        ],
    ),
    (
        REFRESH_CLIENT,
        [
            "Renewing the session in the browser before it runs out",
            "I need the final cookie lifetime from Server side before I set the timer",
            "src/auth/session.ts, to expose when the session ends",
            "How long the cookie lasts now. I assume one day",
        ],
    ),
    (
        REFRESH_TESTS,
        [
            "Finished: token rotation is covered and 7 tests pass",
            "Nothing",
            "test/auth/tokens.spec.ts, if the cookie changes again",
            "Whether the paths entry in tsconfig.json is right for the build too",
        ],
    ),
    (
        SEARCH,
        [
            "Tuning the limit in src/search/search-service.ts",
            "The order test in berths-api.spec.ts still fails, and I have tried three limits",
            "Rank before cutting the list, instead of another limit",
            "Whether a limit can ever keep the order",
        ],
    ),
    (
        UPLOAD,
        [
            "Making the upload queue settle only when every file is done",
            "Nothing",
            "src/upload/upload-queue.ts",
            "I skipped one test, so my claim that all tests pass is too strong",
        ],
    ),
    (
        ROUTER,
        [
            "Moving the routes to version 7",
            "I cannot clear the dist folder until you allow the command",
            "Build again, then push the branch",
            "Whether the old bookmarks still open the right page",
        ],
    ),
    (
        WIZARD,
        [
            "Writing the import rules",
            "Two rows with the same email: is that an update or a mistake?",
            "src/import/import-wizard.tsx, to join the parser and the screens",
            "What to do with duplicate customers",
        ],
    ),
    (
        WIZARD_PARSER,
        [
            "Reading Excel files. The CSV reader is written but not tested",
            "The test runner cannot find @/lib/env",
            "test/import/csv-reader.test.ts",
            "Why the module is there and still cannot be found",
        ],
    ),
    (
        WIZARD_SCREENS,
        [
            "Building the four screens, now the column step",
            "The preview needs real rows from the CSV reader and the Excel files",
            "src/import/import-wizard.tsx and src/import/preview-step.tsx",
            "How many rows the preview can show before it gets slow",
        ],
    ),
    (
        RENAME,
        [
            "Checking links to the old settings page",
            "Nothing",
            "src/app/menu.tsx",
            "Whether to keep a redirect from the old address",
        ],
    ),
    (
        MIGRATE,
        [
            "Stopped after the migration was rolled back",
            "Some customers already have an address row",
            "db/migrations/0042_addresses.sql",
            "Where the older address rows came from",
        ],
    ),
];

fn line(session: &str, column: &str) -> Option<&'static str> {
    let (_, lines) = LINES.iter().find(|(id, _)| *id == session)?;
    let at = match column.to_ascii_lowercase().as_str() {
        "doing" | "done" => 0,
        "in the way" => 1,
        "next" | "files" => 2,
        "least sure" | "watch out" => 3,
        _ => return None,
    };
    Some(lines[at])
}

/// A scripted answer in the asked form, or `None` when the script has nothing to say to these columns.
pub fn answer(session: &str, columns: &[String]) -> Option<String> {
    let lines: Vec<String> =
        columns.iter().filter_map(|column| line(session, column).map(|text| format!("**{column}:** {text}"))).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Plays a question and its scripted answer. Working agents finish a thought first, so answers trickle in.
pub fn play(store: &Store, id: &Id, question: &str, columns: &[String], now: Millis) -> Option<Vec<Beat>> {
    let answer = answer(id, columns)?;
    let session = store.session(id)?;
    let live = session.run.is_live();
    let order = LINES.iter().position(|(known, _)| **id == **known).unwrap_or_default() as u64;
    let wait = 900 + (order * 1_700) % 6_100;
    let stamp = format!("{}_{}", id.trim_start_matches("ses_"), now as u64);
    let (sent, message) = (format!("msg_roll_{stamp}_ask"), format!("msg_roll_{stamp}_answer"));
    let mut b = Builder::new(now, format!("evt_roll_{stamp}"));
    b.push(
        0,
        "session.inbox.enqueued",
        json!({"sessionID": id, "inboxID": sent, "item": {"type": "user", "payload": {"text": question}, "delivery": "steer"}}),
    );
    if !live {
        execution(&mut b, 60, id, "session.execution.started");
    }
    let agent = session.info.agent.clone().unwrap_or_default();
    b.push(wait, "session.inbox.delivered", json!({"sessionID": id, "inboxID": sent}));
    step_started(&mut b, wait + 700, id, &message, &agent, &session.info.model.clone().unwrap_or_default());
    let end = text_stream(&mut b, wait + 1_500, id, &message, 0, &answer);
    step_streamed(&mut b, end + 60, id, &message);
    let finish = if live { "tool-calls" } else { "stop" };
    let spent = StepEnd { finish, cost: 0.004, tokens: tokens(21_000.0, 90.0, 20.0, 19_000.0, 0.0), files: &[] };
    step_ended(&mut b, end + 200, id, &message, &spent);
    if !live {
        execution(&mut b, end + 400, id, "session.execution.succeeded");
    }
    Some(b.finish())
}
