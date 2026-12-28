//! What is known about why the service could not be reached, read back from the reasons `discovery` gives.

/// Only causes `discovery` names. Everything else stays [`Failure::Other`], so no cause is ever made up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No `banyancode` command on the PATH.
    NotInstalled,
    /// The command is there but the system would not run it.
    CannotRun {
        program: String,
        cause: Option<String>,
    },
    /// `banyancode service start` ended with an error, and its last line if it printed one.
    NotStarted {
        line: Option<String>,
    },
    /// The service was started and stayed silent.
    Slow,
    /// Nothing answered at BANYANCODE_SERVER_URL.
    WrongAddress {
        url: String,
    },
    Other,
}

/// A failure in words the user can act on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Advice {
    pub title: String,
    pub text: String,
    /// What the command below does, and the command itself.
    pub command: Option<(&'static str, String)>,
    pub hint: Option<&'static str>,
}

impl Failure {
    pub fn parse(reason: &str) -> Self {
        let reason = reason.trim();
        if reason.starts_with("BanyanCode is not installed.") {
            return Self::NotInstalled;
        }
        if reason.starts_with("The BanyanCode service did not answer within") {
            return Self::Slow;
        }
        if reason.starts_with("The BanyanCode service did not start.") {
            return Self::NotStarted { line: None };
        }
        if let Some(line) = reason.strip_prefix("The BanyanCode service did not start:") {
            let line = line.trim();
            return Self::NotStarted { line: (!line.is_empty()).then(|| line.to_owned()) };
        }
        if let Some(rest) = reason.strip_prefix("Could not run ") {
            let (program, cause) = match rest.rsplit_once(": ") {
                Some((program, cause)) => (program, Some(cause.to_owned())),
                None => (rest, None),
            };
            return Self::CannotRun { program: program.trim_end_matches('.').to_owned(), cause };
        }
        let address = reason
            .strip_prefix("No BanyanCode server answered at ")
            .and_then(|rest| rest.split_once(". Check BANYANCODE_SERVER_URL"));
        match address {
            Some((url, _)) => Self::WrongAddress { url: url.to_owned() },
            None => Self::Other,
        }
    }

    pub fn advice(&self) -> Advice {
        match self {
            Self::NotInstalled => Advice {
                title: "BanyanCode is not installed".into(),
                text: "This app shows the work of the BanyanCode service, and there is no banyancode command on this \
                       computer yet. Run this in a terminal, then try again."
                    .into(),
                command: Some(("Install it", "npm install -g banyancode".into())),
                hint: Some("Installed it a moment ago? Restart this app so it finds the new command."),
            },
            Self::CannotRun { program, cause } => Advice {
                title: "The banyancode command did not run".into(),
                text: match cause {
                    Some(cause) => format!("Your system would not run {program}. It says: {cause}"),
                    None => format!("Your system would not run {program}."),
                },
                command: Some(("Install it again", "npm install -g banyancode".into())),
                hint: None,
            },
            Self::NotStarted { line } => Advice {
                title: "The BanyanCode service did not start".into(),
                text: match line {
                    Some(line) => format!("It stopped with this message: {line}"),
                    None => "It stopped without saying why.".into(),
                },
                command: Some(("Check the install, service and config", "banyancode doctor".into())),
                hint: None,
            },
            Self::Slow => Advice {
                title: "The BanyanCode service is not answering".into(),
                text:
                    "It was started, but did not answer within 30 seconds. It may still be coming up, so try again in \
                       a moment."
                        .into(),
                command: Some(("See if it is running", "banyancode service status".into())),
                hint: None,
            },
            Self::WrongAddress { url } => Self::address(url),
            Self::Other => Advice {
                title: "BanyanCode is not reachable".into(),
                text: "The app could not connect to the BanyanCode service. The details below say what it ran into."
                    .into(),
                command: Some(("Check the install, service and config", "banyancode doctor".into())),
                hint: None,
            },
        }
    }

    fn address(url: &str) -> Advice {
        let title = "No BanyanCode server at that address".into();
        let hint = Some("The app reads the variable when it starts, so restart it after a change.");
        if !url.starts_with("http://") {
            return Advice {
                title,
                text: format!(
                    "BANYANCODE_SERVER_URL is set to {url}, and this app only connects to addresses that start with \
                     http://. Correct the variable, or clear it to use the service on this computer."
                ),
                command: None,
                hint,
            };
        }
        Advice {
            title,
            text: format!(
                "BANYANCODE_SERVER_URL points to {url}, and nothing there answered as BanyanCode. Check that the \
                 server is running and that the address and password are right, or clear the variable to use the \
                 service on this computer."
            ),
            command: Some(("See what answers there", format!("curl {}/api/info", url.trim_end_matches('/')))),
            hint,
        }
    }
}

/// A stretch of time in words that change at most once a minute.
pub fn span(seconds: f64) -> String {
    let minutes = (seconds.max(0.0) / 60.0) as u64;
    let count = |n: u64, unit: &str| format!("{n} {unit}{}", if n == 1 { "" } else { "s" });
    match minutes {
        0 => "a moment".into(),
        1..60 => count(minutes, "minute"),
        60..1440 => count(minutes / 60, "hour"),
        _ => count(minutes / 1440, "day"),
    }
}

/// Seconds until [`span`] says something else, so a clock need not tick in between.
pub fn until_next(seconds: f64) -> f64 {
    let step = match seconds {
        ..3600.0 => 60.0,
        3600.0..86_400.0 => 3600.0,
        _ => 86_400.0,
    };
    let seconds = seconds.max(0.0);
    step - seconds % step
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_known_reason_is_recognised() {
        let known = [
            (crate::discovery::NOT_INSTALLED, Failure::NotInstalled),
            (
                "Could not run C:\\npm\\banyancode.cmd: Access is denied. (os error 5)",
                Failure::CannotRun {
                    program: "C:\\npm\\banyancode.cmd".into(),
                    cause: Some("Access is denied. (os error 5)".into()),
                },
            ),
            (
                "The BanyanCode service did not start: port 4096 is taken",
                Failure::NotStarted { line: Some("port 4096 is taken".into()) },
            ),
            (
                "The BanyanCode service did not start. Run banyancode service start to see why.",
                Failure::NotStarted { line: None },
            ),
            ("The BanyanCode service did not answer within 30 seconds. Try again in a moment.", Failure::Slow),
            (
                "No BanyanCode server answered at http://10.0.0.2:4096. Check BANYANCODE_SERVER_URL and the server.",
                Failure::WrongAddress { url: "http://10.0.0.2:4096".into() },
            ),
        ];
        for (reason, failure) in known {
            assert_eq!(Failure::parse(reason), failure, "{reason}");
        }
    }

    #[test]
    fn an_unknown_reason_names_no_cause() {
        for reason in ["", "the socket caught fire", "Could not reach the BanyanCode service."] {
            assert_eq!(Failure::parse(reason), Failure::Other, "{reason}");
        }
    }

    #[test]
    fn an_address_without_http_gets_no_command_that_cannot_help() {
        let advice = Failure::WrongAddress { url: "https://box:1".into() }.advice();
        assert!(advice.command.is_none());
        let advice = Failure::WrongAddress { url: "http://box:1/".into() }.advice();
        assert_eq!(advice.command.map(|(_, command)| command).as_deref(), Some("curl http://box:1/api/info"));
    }

    #[test]
    fn a_span_reads_plainly_and_says_when_it_changes() {
        let said =
            [(0.0, "a moment"), (59.9, "a moment"), (60.0, "1 minute"), (3599.0, "59 minutes"), (7300.0, "2 hours")];
        for (seconds, text) in said {
            assert_eq!(span(seconds), text);
            assert_ne!(span(seconds + until_next(seconds) + 0.001), text);
            assert_eq!(span(seconds + until_next(seconds) - 0.05), text);
        }
        assert_eq!(span(-5.0), "a moment");
    }
}
