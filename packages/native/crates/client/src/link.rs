//! Links to a place in the app, such as `banyancode://session/ses_x?message=msg_y&view=review`.
//!
//! A link only shows a place. It cannot start, send or change anything, it never names a file outside
//! the project, and parts this version does not know are skipped, so an older app opens a newer link.

use std::fmt;

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};

use crate::model::{Id, Millis};
use crate::place::Place;

pub const SCHEME: &str = "banyancode://";

/// Longer than any real place, short enough that a pasted book is not taken for a link.
const LONGEST: usize = 4096;
const LONGEST_ID: usize = 128;
const LONGEST_PATH: usize = 1024;
/// How far into a copied text a link is looked for.
const LOOK: usize = 64 * 1024;
/// The last moment a date can hold in the formats people exchange, in epoch milliseconds.
const LAST_MOMENT: u64 = 8_640_000_000_000_000;

/// The terminal is left out: showing it starts a shell, and a link must not start anything.
const VIEWS: [&str; 4] = ["grove", "map", "agents", "review"];

const PLAIN: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~').remove(b'/');

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub place: Place,
    /// The session at the top, when the place is in one of its subagents.
    pub lead: Option<Id>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Broken {
    Missing,
    Damaged,
    /// The link leads somewhere this version does not have.
    Unknown,
    Outside,
}

impl fmt::Display for Broken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "There is no BanyanCode link there.",
            Self::Damaged => "That link is damaged. Copy it again.",
            Self::Unknown => "This version of BanyanCode does not know that kind of link.",
            Self::Outside => "That link leads to a file outside the project, so it was not opened.",
        })
    }
}

impl std::error::Error for Broken {}

impl Link {
    /// The link as text, or None when the place cannot be put in one.
    pub fn write(&self) -> Option<String> {
        let place = &self.place;
        let mut link = String::from(SCHEME);
        let mut parts: Vec<(&str, String)> = Vec::new();
        match &place.session {
            Some(session) => {
                let lead = self.lead.as_ref().unwrap_or(session);
                link.push_str("session/");
                link.push_str(checked(lead)?);
                if lead != session {
                    parts.push(("agent", checked(session)?.to_owned()));
                }
                if let Some(message) = &place.message {
                    parts.push(("message", checked(message)?.to_owned()));
                    if let Some(call) = &place.call {
                        parts.push(("call", printable(call).then(|| call.clone())?));
                    }
                }
            }
            None => link.push_str("here"),
        }
        if let Some(file) = &place.file {
            parts.push(("file", inside(file).then(|| file.clone())?));
        }
        if let Some(view) = place.view.as_deref().filter(|view| VIEWS.contains(view)) {
            parts.push(("view", view.to_owned()));
        }
        // Rounded up, so what happened in that very millisecond still shows.
        if let Some(at) = place.at.map(f64::ceil).filter(|at| (1.0..=LAST_MOMENT as f64).contains(at)) {
            parts.push(("at", format!("{at:.0}")));
        }
        if place.session.is_none() && parts.is_empty() {
            return None;
        }
        for (ix, (key, value)) in parts.iter().enumerate() {
            link.push(if ix == 0 { '?' } else { '&' });
            link.push_str(key);
            link.push('=');
            link.extend(utf8_percent_encode(value, PLAIN));
        }
        (link.len() <= LONGEST).then_some(link)
    }

    /// Reads the first link in a text. Quotes, brackets, markdown and words around it do not matter.
    pub fn read(text: &str) -> Result<Self, Broken> {
        let link = find(text).ok_or(Broken::Missing)?;
        if link.len() > LONGEST {
            return Err(Broken::Damaged);
        }
        let rest = link[SCHEME.len()..].split('#').next().unwrap_or_default();
        let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
        let mut place = Place::default();
        let mut lead = None;
        match path.trim_end_matches('/').split_once('/') {
            Some(("session", id)) => lead = Some(Id::from(checked(id).ok_or(Broken::Damaged)?)),
            None if path.trim_end_matches('/') == "here" => {}
            _ => return Err(Broken::Unknown),
        }
        place.session = lead.clone();
        let mut seen: Vec<&str> = Vec::new();
        for (key, value) in query.split('&').filter_map(|part| part.split_once('=')) {
            // The first one counts, so nothing added to the end changes where a link leads.
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            let value = || percent_decode_str(value).decode_utf8().map_err(|_| Broken::Damaged);
            let id = || value().and_then(|id| checked(&id).map(Id::from).ok_or(Broken::Damaged));
            match key {
                "agent" if lead.is_some() => place.session = Some(id()?),
                "message" if lead.is_some() => place.message = Some(id()?),
                "call" if lead.is_some() => {
                    let call = value()?;
                    place.call = Some(printable(&call).then(|| call.into_owned()).ok_or(Broken::Damaged)?);
                }
                "file" => {
                    let file = value()?;
                    place.file = Some(inside(&file).then(|| file.into_owned()).ok_or(Broken::Outside)?);
                }
                "view" => {
                    let name = value()?;
                    place.view = VIEWS.contains(&name.as_ref()).then(|| name.into_owned());
                }
                "at" => place.at = Some(moment(value()?.as_ref()).ok_or(Broken::Damaged)?),
                _ => {}
            }
        }
        if place.message.is_none() {
            place.call = None;
        }
        if place.is_empty() {
            return Err(Broken::Unknown);
        }
        lead = lead.filter(|lead| place.session.as_ref() != Some(lead));
        Ok(Self { place, lead })
    }
}

/// A path as the project knows it, or None when it is not inside the project folder.
pub fn in_project(directory: &str, path: &str) -> Option<String> {
    let clean = |text: &str| text.replace('\\', "/");
    let (folder, path) = (clean(directory), clean(path));
    let folder = folder.trim_end_matches('/');
    let relative = match path.strip_prefix(folder).and_then(|rest| rest.strip_prefix('/')) {
        Some(rest) if !folder.is_empty() => rest,
        _ => path.strip_prefix("./").unwrap_or(&path),
    };
    inside(relative).then(|| relative.to_owned())
}

/// Takes a link to open out of the command line: `--open <link>`, `--open=<link>` or the link alone,
/// which is how the system passes one on. What is left is the app's other arguments.
pub fn split_arguments(arguments: Vec<String>) -> (Option<String>, Vec<String>) {
    let mut link = None;
    let mut rest = Vec::with_capacity(arguments.len());
    let mut arguments = arguments.into_iter().peekable();
    while let Some(argument) = arguments.next() {
        let found = if argument == "--open" {
            Some(arguments.next_if(|next| !next.starts_with("--")).unwrap_or_default())
        } else if let Some(value) = argument.strip_prefix("--open=") {
            Some(value.to_owned())
        } else if starts(argument.as_bytes()) {
            Some(argument)
        } else {
            rest.push(argument);
            None
        };
        link = link.or(found);
    }
    (link, rest)
}

fn starts(bytes: &[u8]) -> bool {
    bytes.get(..SCHEME.len()).is_some_and(|head| head.eq_ignore_ascii_case(SCHEME.as_bytes()))
}

fn find(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let last = bytes.len().min(LOOK);
    let start = (0..last).find(|&at| starts(&bytes[at..]) && (at == 0 || !bytes[at - 1].is_ascii_alphanumeric()))?;
    let length = bytes[start..]
        .iter()
        .position(|letter| !letter.is_ascii_alphanumeric() && !b"-_.~%/?=&#:".contains(letter))
        .unwrap_or(bytes.len() - start);
    // Every byte in between is ASCII, so both ends are letter boundaries.
    Some(text[start..start + length].trim_end_matches(['.', '?', '&', '#']))
}

/// Ids go into addresses of the service, so only the letters ids are made of may pass.
fn checked(id: &str) -> Option<&str> {
    let fine = (1..=LONGEST_ID).contains(&id.len())
        && id.bytes().all(|letter| letter.is_ascii_alphanumeric() || matches!(letter, b'_' | b'-'));
    fine.then_some(id)
}

/// Providers name their calls as they like. They are only ever compared, never used as a path.
fn printable(text: &str) -> bool {
    (1..=LONGEST_ID * 2).contains(&text.len()) && !text.chars().any(char::is_control)
}

fn inside(path: &str) -> bool {
    let bytes = path.as_bytes();
    (1..=LONGEST_PATH).contains(&bytes.len())
        && !path.chars().any(char::is_control)
        && !matches!(bytes[0], b'/' | b'\\' | b'~')
        && bytes.get(1) != Some(&b':')
        && path.split(['/', '\\']).all(|part| part != "..")
}

fn moment(text: &str) -> Option<Millis> {
    let digits = !text.is_empty() && text.bytes().all(|letter| letter.is_ascii_digit());
    let at = digits.then(|| text.parse::<u64>().ok()).flatten()?;
    (1..=LAST_MOMENT).contains(&at).then_some(at as Millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_junk_links() {
        for junk in [
            "",
            "hello",
            "https://example.com/session/abc",
            "banyancode://",
            "banyancode://session/",
            "banyancode://session/..%2Fetc",
            "banyancode://session/a/b",
            "banyancode://session/abc?message=../x",
            "banyancode://session/abc?file=/etc/passwd",
            "banyancode://session/abc?file=C%3A%5CWindows%5Cx",
            "banyancode://session/abc?file=src%2F..%2F..%2Fsecret.rs",
            "banyancode://session/abc?file=%7E%2Fsecret.rs",
            "banyancode://session/abc?at=never",
            "banyancode://unknown/abc",
        ] {
            assert!(Link::read(junk).is_err(), "accepted junk: {junk:?}");
        }
    }

    #[test]
    fn reads_a_plain_link() {
        let link = Link::read("banyancode://session/abc123?message=msg1&file=src%2Fmain.rs&view=map")
            .unwrap_or_else(|_| panic!("a plain link was refused"));
        assert_eq!(link.place.session.as_deref(), Some("abc123"));
        assert_eq!(link.place.message.as_deref(), Some("msg1"));
        assert_eq!(link.place.file.as_deref(), Some("src/main.rs"));
        assert_eq!(link.place.view.as_deref(), Some("map"));
    }
}
