//! Places the user keeps to come back to, each with an optional note. Pure: the app does the saving.

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::model::{Id, Millis};
use crate::place::Place;

/// The shape written now. A file with a higher number was written by a newer app.
const VERSION: u64 = 1;
/// One pin for each of the keys 1 to 9.
pub const PINS: u8 = 9;
/// Enough of a message to recognise it when the session is gone.
const KEPT: usize = 600;
/// Two moments closer than this are the same one: nobody can aim at the time bar more exactly.
const SAME_MOMENT: Millis = 2_000.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Message,
    File,
    Agent,
    #[default]
    Session,
    View,
    Moment,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bookmark {
    pub id: u64,
    pub kind: Kind,
    pub place: Place,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The lead session it belongs to, which the list groups by.
    pub root: Option<Id>,
    /// That session's title when it was last seen, for when the session is gone.
    pub session: String,
    /// The agent, or "You".
    pub who: String,
    /// The start of the message, or what else tells this place apart.
    pub snippet: String,
    /// When the message was written, or the moment itself.
    pub at: Millis,
    pub created: Millis,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin: Option<u8>,
}

impl Bookmark {
    /// The first line that says something, without Markdown marks at its start.
    pub fn line(&self) -> &str {
        first_line(&self.snippet)
    }

    /// The note, or what was bookmarked when there is none.
    pub fn title(&self) -> &str {
        let note = first_line(&self.note);
        if !note.is_empty() {
            return note;
        }
        let line = self.line();
        if line.is_empty() { &self.session } else { line }
    }

    fn same(&self, kind: Kind, place: &Place) -> bool {
        if self.kind != kind {
            return false;
        }
        let here = &self.place;
        match kind {
            Kind::Message => here.session == place.session && here.message == place.message && here.call == place.call,
            Kind::File => here.file == place.file && here.session == place.session,
            Kind::Agent | Kind::Session => here.session == place.session,
            Kind::View => here.view == place.view && here.session == place.session,
            Kind::Moment => {
                let near = here.at.zip(place.at).is_some_and(|(a, b)| (a - b).abs() <= SAME_MOMENT);
                near && here.session == place.session
            }
        }
    }
}

fn first_line(text: &str) -> &str {
    text.lines()
        .map(|line| line.trim().trim_start_matches(['#', '>', '-', '*', ' ']).trim())
        .find(|line| !line.is_empty() && !line.starts_with("```"))
        .unwrap_or_default()
}

/// Cuts a long message at a word, so the file stays small.
pub fn shorten(text: &str) -> String {
    let text = text.trim();
    let Some((end, _)) = text.char_indices().nth(KEPT) else { return text.to_owned() };
    let cut = &text[..end];
    let cut = cut.rfind(char::is_whitespace).map_or(cut, |at| &cut[..at]);
    format!("{}…", cut.trim_end())
}

/// "now", "12m ago", "3h ago", "5d ago".
pub fn ago(then: Millis, now: Millis) -> String {
    let minutes = ((now - then) / 60_000.0).max(0.0) as u64;
    match minutes {
        0 => "now".to_owned(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        _ => format!("{}d ago", minutes / 1440),
    }
}

/// "2026-12-28 14:05 UTC". Notes travel to people elsewhere, so the zone is always the same and always said.
pub fn stamp(at: Millis) -> String {
    let minutes = (at / 60_000.0).floor() as i64;
    let (days, minute) = (minutes.div_euclid(1440), minutes.rem_euclid(1440));
    // Days to a date, counting years from March so a leap day comes last.
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day = shifted.rem_euclid(146_097);
    let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
    let rest = day - (365 * year + year / 4 - year / 100);
    let month = (5 * rest + 2) / 153;
    let date = rest - (153 * month + 2) / 5 + 1;
    let month = if month < 10 { month + 3 } else { month - 9 };
    let year = year + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{date:02} {:02}:{:02} UTC", minute / 60, minute % 60)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pinned {
    /// Reached with this number now.
    At(u8),
    Off,
    /// All nine numbers are taken.
    Full,
}

/// One section of the list.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    /// None for the pinned ones.
    pub root: Option<Id>,
    pub title: String,
    pub ids: Vec<u64>,
}

/// What came out of a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Loaded {
    pub bookmarks: Bookmarks,
    /// Something in the file was not understood, so the file must be copied before it is written over.
    pub keep_copy: bool,
    /// Entries that could not be read. None when the whole file could not be.
    pub skipped: Option<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Bookmarks {
    items: Vec<Bookmark>,
    next: u64,
}

impl Bookmarks {
    /// Reads a file entry by entry, so one bad bookmark never costs the others.
    pub fn load(text: &str) -> Loaded {
        if text.trim().is_empty() {
            return Loaded { skipped: Some(0), ..Loaded::default() };
        }
        let unreadable = Loaded { keep_copy: true, ..Loaded::default() };
        let Ok(value) = serde_json::from_str::<Value>(text) else { return unreadable };
        let Some(entries) = value.get("bookmarks").and_then(Value::as_array) else { return unreadable };
        let mut bookmarks = Self::default();
        let mut skipped = 0;
        for entry in entries {
            match serde_json::from_value::<Bookmark>(entry.clone()) {
                Ok(bookmark) if !bookmark.place.is_empty() => bookmarks.take(bookmark),
                _ => skipped += 1,
            }
        }
        let newer = value.get("version").and_then(Value::as_u64).is_some_and(|version| version > VERSION);
        Loaded { bookmarks, keep_copy: newer || skipped > 0, skipped: Some(skipped) }
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&serde_json::json!({ "version": VERSION, "bookmarks": self.items }))
            .unwrap_or_default()
    }

    /// Puts a stored or removed bookmark in, giving way where its id or pin is already used.
    fn take(&mut self, mut bookmark: Bookmark) {
        if bookmark.id == 0 || self.get(bookmark.id).is_some() {
            bookmark.id = self.next + 1;
        }
        let free = |pin: &u8| (1..=PINS).contains(pin) && self.pin(*pin).is_none();
        bookmark.pin = bookmark.pin.filter(free);
        self.next = self.next.max(bookmark.id);
        self.items.push(bookmark);
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Bookmark> {
        self.items.iter()
    }

    pub fn get(&self, id: u64) -> Option<&Bookmark> {
        self.items.iter().find(|bookmark| bookmark.id == id)
    }

    pub fn find(&self, kind: Kind, place: &Place) -> Option<&Bookmark> {
        self.items.iter().find(|bookmark| bookmark.same(kind, place))
    }

    /// Keeps a place. One that is already kept is left as it is: the answer says which and whether it is new.
    pub fn add(&mut self, bookmark: Bookmark) -> (u64, bool) {
        if let Some(known) = self.find(bookmark.kind, &bookmark.place) {
            return (known.id, false);
        }
        self.take(Bookmark { id: 0, pin: None, ..bookmark });
        (self.next, true)
    }

    /// Changes one bookmark. The answer says whether anything is different now.
    fn change(&mut self, id: u64, edit: impl FnOnce(&mut Bookmark)) -> bool {
        let Some(bookmark) = self.items.iter_mut().find(|bookmark| bookmark.id == id) else { return false };
        let before = bookmark.clone();
        edit(bookmark);
        *bookmark != before
    }

    pub fn note(&mut self, id: u64, note: &str) -> bool {
        self.change(id, |bookmark| bookmark.note = note.trim().to_owned())
    }

    /// Takes over what the live session says now: a new title, or a message that has grown since.
    pub fn learn(&mut self, id: u64, session: Option<&str>, who: Option<&str>, snippet: Option<&str>) -> bool {
        self.change(id, |bookmark| {
            let set = |field: &mut String, value: Option<&str>| {
                if let Some(value) = value.filter(|value| !value.is_empty() && value != field) {
                    *field = value.to_owned();
                }
            };
            set(&mut bookmark.session, session);
            set(&mut bookmark.who, who);
            set(&mut bookmark.snippet, snippet);
        })
    }

    pub fn remove(&mut self, id: u64) -> Option<Bookmark> {
        let ix = self.items.iter().position(|bookmark| bookmark.id == id)?;
        Some(self.items.remove(ix))
    }

    /// Undoes a removal, with its pin when no other took it.
    pub fn restore(&mut self, bookmark: Bookmark) {
        self.take(bookmark);
    }

    /// Pins under the lowest free number, or lets go. The other pins keep their numbers.
    pub fn toggle_pin(&mut self, id: u64) -> Pinned {
        let free = (1..=PINS).find(|pin| self.pin(*pin).is_none());
        let mut result = Pinned::Off;
        self.change(id, |bookmark| {
            if bookmark.pin.take().is_some() {
                return;
            }
            bookmark.pin = free;
            result = free.map_or(Pinned::Full, Pinned::At);
        });
        result
    }

    pub fn pin(&self, number: u8) -> Option<&Bookmark> {
        self.items.iter().find(|bookmark| bookmark.pin == Some(number))
    }

    pub fn pinned(&self) -> Vec<&Bookmark> {
        let mut pinned: Vec<_> = self.items.iter().filter(|bookmark| bookmark.pin.is_some()).collect();
        pinned.sort_by_key(|bookmark| bookmark.pin);
        pinned
    }

    /// Pinned first, then a section per session. The newest comes first, among sections too.
    pub fn groups(&self) -> Vec<Group> {
        let mut rest: Vec<_> = self.items.iter().filter(|bookmark| bookmark.pin.is_none()).collect();
        rest.sort_by(|a, b| b.created.total_cmp(&a.created).then(b.id.cmp(&a.id)));
        let pinned: Vec<u64> = self.pinned().iter().map(|bookmark| bookmark.id).collect();
        let mut groups = Vec::new();
        if !pinned.is_empty() {
            groups.push(Group { root: None, title: "Pinned".into(), ids: pinned });
        }
        let first = groups.len();
        let mut known: FxHashMap<Option<&Id>, usize> = FxHashMap::default();
        for bookmark in rest {
            let ix = *known.entry(bookmark.root.as_ref()).or_insert(groups.len());
            if ix == groups.len() {
                let title = if bookmark.session.is_empty() { "Untitled session" } else { &bookmark.session };
                groups.push(Group { root: bookmark.root.clone(), title: title.to_owned(), ids: Vec::new() });
            }
            debug_assert!(ix >= first);
            groups[ix].ids.push(bookmark.id);
        }
        groups
    }

    /// The bookmarks of one session as a short Markdown list, in the order things happened. None without any.
    pub fn notes(&self, root: &str) -> Option<(usize, String)> {
        let mut mine: Vec<_> = self.items.iter().filter(|bookmark| bookmark.root.as_deref() == Some(root)).collect();
        mine.sort_by(|a, b| a.at.total_cmp(&b.at).then(a.id.cmp(&b.id)));
        let title = mine.last().map(|bookmark| bookmark.session.trim()).filter(|title| !title.is_empty());
        let mut text = format!("### Notes from \"{}\"\n", title.unwrap_or("Untitled session"));
        for bookmark in &mine {
            let from = match bookmark.who.as_str() {
                "" => stamp(bookmark.at),
                who => format!("{who}, {}", stamp(bookmark.at)),
            };
            let line = match bookmark.kind {
                Kind::Session => "The whole session".to_owned(),
                Kind::View => format!("The {} view", bookmark.line()),
                _ => bookmark.line().to_owned(),
            };
            let note = bookmark.note.split_whitespace().collect::<Vec<_>>().join(" ");
            text.push('\n');
            match (note.as_str(), line.as_str()) {
                ("", "") => text.push_str(&format!("- {from}")),
                ("", line) => text.push_str(&format!("- {line} ({from})")),
                (note, "") => text.push_str(&format!("- **{note}** ({from})")),
                (note, line) => text.push_str(&format!("- **{note}** ({from})\n  > {line}")),
            }
        }
        (!mine.is_empty()).then(|| (mine.len(), text + "\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(session: &str, id: &str, created: Millis) -> Bookmark {
        Bookmark {
            kind: Kind::Message,
            place: Place::message(session.into(), id.into()),
            root: Some(session.into()),
            session: format!("Session {session}"),
            who: "coder".into(),
            snippet: format!("Text of {id}"),
            at: created,
            created,
            ..Bookmark::default()
        }
    }

    #[test]
    fn keeping_the_same_place_twice_finds_the_first() {
        let mut all = Bookmarks::default();
        let (first, new) = all.add(message("s", "m1", 1.0));
        assert!(new);
        all.note(first, "  check this  ");
        let mut again = message("s", "m1", 9.0);
        again.place.view = Some("map".into());
        assert_eq!(all.add(again), (first, false));
        assert_eq!(all.get(first).map(|known| known.note.as_str()), Some("check this"));
        assert!(all.add(message("s", "m2", 2.0)).1);
        assert!(all.add(Bookmark { kind: Kind::Session, ..message("s", "m1", 1.0) }).1);
    }

    #[test]
    fn close_moments_are_one() {
        let moment = |at: Millis| Bookmark {
            kind: Kind::Moment,
            place: Place { at: Some(at), ..Place::session("s".into()) },
            ..Bookmark::default()
        };
        let mut all = Bookmarks::default();
        let (first, _) = all.add(moment(10_000.0));
        assert_eq!(all.add(moment(11_500.0)), (first, false));
        assert!(all.add(moment(20_000.0)).1);
    }

    #[test]
    fn pins_keep_their_numbers() {
        let mut all = Bookmarks::default();
        let ids: Vec<u64> = (0..11).map(|ix| all.add(message("s", &format!("m{ix}"), ix as f64)).0).collect();
        for (ix, id) in ids.iter().take(9).enumerate() {
            assert_eq!(all.toggle_pin(*id), Pinned::At(ix as u8 + 1));
        }
        assert_eq!(all.toggle_pin(ids[9]), Pinned::Full);
        assert_eq!(all.toggle_pin(ids[1]), Pinned::Off);
        assert_eq!(all.pin(3).map(|bookmark| bookmark.id), Some(ids[2]));
        assert_eq!(all.toggle_pin(ids[10]), Pinned::At(2));
        let numbers: Vec<_> = all.pinned().iter().map(|bookmark| bookmark.pin).collect();
        assert_eq!(numbers, (1..=9).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn undo_brings_back_the_note_and_the_pin_unless_taken() {
        let mut all = Bookmarks::default();
        let (a, _) = all.add(message("s", "a", 1.0));
        let (b, _) = all.add(message("s", "b", 2.0));
        all.toggle_pin(a);
        let removed = all.remove(a).unwrap();
        assert!(all.pin(1).is_none());
        all.restore(removed.clone());
        assert_eq!(all.pin(1).map(|bookmark| bookmark.id), Some(a));
        all.remove(a);
        all.toggle_pin(b);
        all.restore(removed);
        assert_eq!(all.pin(1).map(|bookmark| bookmark.id), Some(b));
        assert_eq!(all.get(a).and_then(|bookmark| bookmark.pin), None);
    }

    #[test]
    fn pinned_come_first_then_sessions_by_their_newest() {
        let mut all = Bookmarks::default();
        let old = all.add(message("one", "a", 1.0)).0;
        let mid = all.add(message("two", "b", 2.0)).0;
        let new = all.add(message("one", "c", 3.0)).0;
        let pin = all.add(message("two", "d", 0.0)).0;
        all.toggle_pin(pin);
        let groups: Vec<_> = all.groups().into_iter().map(|group| (group.title, group.ids)).collect();
        let expected = [("Pinned", vec![pin]), ("Session one", vec![new, old]), ("Session two", vec![mid])];
        assert_eq!(groups, expected.map(|(title, ids)| (title.to_owned(), ids)));
    }

    #[test]
    fn survives_saving_and_loading() {
        let mut all = Bookmarks::default();
        let (id, _) = all.add(message("s", "a", 5.0));
        all.note(id, "why");
        all.toggle_pin(id);
        let loaded = Bookmarks::load(&all.to_json());
        assert_eq!(loaded, Loaded { bookmarks: all, keep_copy: false, skipped: Some(0) });
    }

    #[test]
    fn a_damaged_file_asks_for_a_copy() {
        for text in ["{\"bookmarks\": [", "[]", "{\"bookmarks\": 3}"] {
            let loaded = Bookmarks::load(text);
            assert!(loaded.keep_copy && loaded.skipped.is_none() && loaded.bookmarks.is_empty(), "{text}");
        }
        assert!(!Bookmarks::load("").keep_copy);
    }

    #[test]
    fn one_bad_entry_does_not_cost_the_others() {
        let text = r#"{"version":1,"bookmarks":[
            {"id":4,"kind":"message","place":{"session":"s","message":"m"},"pin":1},
            {"id":4,"kind":"message","place":{"session":"s","message":"n"},"pin":1},
            {"id":"no","kind":"message"},
            {"id":7,"kind":"hologram","place":{"session":"s"}},
            {"id":8}]}"#;
        let loaded = Bookmarks::load(text);
        assert_eq!((loaded.bookmarks.len(), loaded.skipped, loaded.keep_copy), (2, Some(3), true));
        let ids: Vec<_> = loaded.bookmarks.iter().map(|bookmark| (bookmark.id, bookmark.pin)).collect();
        assert_eq!(ids, [(4, Some(1)), (5, None)]);
    }

    #[test]
    fn a_newer_file_is_read_and_copied() {
        let text = r#"{"version":2,"colour":"red","bookmarks":[{"id":1,"place":{"session":"s"},"mood":"new"}]}"#;
        let loaded = Bookmarks::load(text);
        assert_eq!((loaded.bookmarks.len(), loaded.keep_copy), (1, true));
    }

    #[test]
    fn reads_well_without_its_session() {
        let mut bookmark = message("s", "m", 0.0);
        bookmark.snippet = "\n## Plan\n\nFirst the route.".into();
        assert_eq!((bookmark.line(), bookmark.title()), ("Plan", "Plan"));
        bookmark.note = "Ask about this".into();
        assert_eq!(bookmark.title(), "Ask about this");
        let long = shorten(&"word ".repeat(400));
        assert!(long.ends_with("word…") && long.chars().count() <= KEPT + 1);
        assert_eq!(shorten(" é "), "é");
    }

    #[test]
    fn learns_new_words_but_never_forgets() {
        let mut all = Bookmarks::default();
        let (id, _) = all.add(message("s", "m", 0.0));
        assert!(all.learn(id, Some("New title"), None, Some("")));
        assert!(!all.learn(id, Some("New title"), Some("coder"), None));
        let known = all.get(id).unwrap();
        assert_eq!((known.session.as_str(), known.snippet.as_str()), ("New title", "Text of m"));
    }

    #[test]
    fn notes_are_markdown_in_the_order_things_happened() {
        let mut all = Bookmarks::default();
        let (late, _) = all.add(message("s", "late", 1_798_466_700_000.0));
        all.add(message("s", "early", 951_782_400_000.0));
        all.add(message("other", "x", 0.0));
        all.add(Bookmark { kind: Kind::Session, who: String::new(), ..message("s", "", 0.0) });
        all.note(late, "Check\nthis");
        assert_eq!(
            all.notes("s"),
            Some((
                3,
                "### Notes from \"Session s\"\n\n- The whole session (1970-01-01 00:00 UTC)\n- Text of early (coder, 2000-02-29 00:00 UTC)\n\
                 - **Check this** (coder, 2026-12-28 14:05 UTC)\n  > Text of late\n"
                    .to_owned()
            ))
        );
        assert_eq!(all.notes("nobody"), None);
    }

    #[test]
    fn times_read_plainly() {
        assert_eq!(ago(0.0, 30_000.0), "now");
        assert_eq!(ago(0.0, 7_500_000.0), "2h ago");
        assert_eq!(ago(5.0, 0.0), "now");
        assert_eq!(stamp(0.0), "1970-01-01 00:00 UTC");
    }
}
