//! Which panels a window has room for, and how large each one is.

/// The sizes a panel may have, in pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub min: f32,
    pub usual: f32,
    pub max: f32,
}

impl Span {
    pub fn clamp(self, size: f32) -> f32 {
        if size.is_nan() { self.usual } else { size.clamp(self.min, self.max) }
    }
}

pub const SESSIONS: Span = Span { min: 200.0, usual: 250.0, max: 420.0 };
pub const CHAT: Span = Span { min: 320.0, usual: 440.0, max: 900.0 };
pub const TIMELINE: Span = Span { min: 88.0, usual: 116.0, max: 280.0 };

/// The least that is left for the stage before the panels give way. Its tabs need this width.
const STAGE_WIDTH: f32 = 380.0;
const STAGE_HEIGHT: f32 = 170.0;
/// Title bar and stage tabs.
const BARS: f32 = 92.0;

/// The size the user chose for each panel, or nothing where they closed it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Wanted {
    pub sessions: Option<f32>,
    pub chat: Option<f32>,
    pub timeline: Option<f32>,
}

/// The size each panel gets. A closed panel gets nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Room {
    pub sessions: f32,
    pub chat: f32,
    pub timeline: f32,
}

/// Fits the panels in a window. The stage takes what is left. When it is too little, the chat
/// gives way first and the session list after it, each down to its smallest size.
pub fn fit(width: f32, height: f32, wanted: Wanted) -> Room {
    let size = |span: Span, wanted: Option<f32>| wanted.map_or(0.0, |size| span.clamp(size));
    let give = |span: Span, size: f32, missing: f32| (size - missing.max(0.0)).max(span.min.min(size));
    let (sessions, chat) = (size(SESSIONS, wanted.sessions), size(CHAT, wanted.chat));
    let chat = give(CHAT, chat, sessions + chat + STAGE_WIDTH - width);
    let sessions = give(SESSIONS, sessions, sessions + chat + STAGE_WIDTH - width);
    let timeline = size(TIMELINE, wanted.timeline);
    let timeline = give(TIMELINE, timeline, timeline + STAGE_HEIGHT + BARS - height);
    Room { sessions, chat, timeline }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Wanted = Wanted { sessions: Some(250.0), chat: Some(440.0), timeline: Some(116.0) };
    const WINDOWS: [(f32, f32); 5] =
        [(760.0, 520.0), (900.0, 600.0), (1440.0, 900.0), (2400.0, 1300.0), (3840.0, 2160.0)];

    #[test]
    fn a_roomy_window_gives_what_was_asked() {
        assert_eq!(fit(1440.0, 900.0, ALL), Room { sessions: 250.0, chat: 440.0, timeline: 116.0 });
    }

    #[test]
    fn the_chat_gives_way_before_the_session_list() {
        let room = fit(1000.0, 600.0, ALL);
        assert_eq!((room.sessions, room.chat), (250.0, 370.0));
        let room = fit(920.0, 600.0, ALL);
        assert_eq!((room.sessions, room.chat), (220.0, 320.0));
    }

    #[test]
    fn panels_stay_in_their_limits_whatever_the_file_says() {
        let sizes = [None, Some(f32::NAN), Some(-40.0), Some(0.0), Some(300.0), Some(f32::INFINITY)];
        for (width, height) in WINDOWS {
            for sessions in sizes {
                for chat in sizes {
                    for timeline in sizes {
                        let room = fit(width, height, Wanted { sessions, chat, timeline });
                        for (span, wanted, got) in [
                            (SESSIONS, sessions, room.sessions),
                            (CHAT, chat, room.chat),
                            (TIMELINE, timeline, room.timeline),
                        ] {
                            match wanted {
                                None => assert_eq!(got, 0.0),
                                Some(_) => assert!((span.min..=span.max).contains(&got), "{got} at {width}"),
                            }
                        }
                        assert!(width - room.sessions - room.chat >= 240.0);
                        assert!(height - room.timeline - BARS >= STAGE_HEIGHT);
                    }
                }
            }
        }
    }
}
