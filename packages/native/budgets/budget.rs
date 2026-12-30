//! Speed budgets shared by the scene and client timing examples.
//!
//! A budgets file is a flat JSON object mapping a bench name to its limit in
//! microseconds. The file is parsed by hand because banyan-scene has no
//! dependencies to parse it with. Bench names here are plain text.

use std::collections::BTreeMap;
use std::fs;

/// Limits by bench name, in microseconds.
pub struct Budgets {
    limits: BTreeMap<String, u64>,
}

/// Splits the budget option out of the example arguments.
/// Accepts the option with a separate path argument or joined with an equals sign.
/// Returns the budget path if any, and the remaining arguments in order.
pub fn take_budget(args: &[String]) -> Result<(Option<String>, Vec<String>), String> {
    let mut budget: Option<String> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut ix = 0;
    while ix < args.len() {
        if args[ix] == "--budget" {
            ix += 1;
            let Some(path) = args.get(ix) else {
                return Err("--budget needs a budgets file path".to_string());
            };
            budget = Some(path.clone());
        } else if let Some(path) = args[ix].strip_prefix("--budget=") {
            if path.is_empty() {
                return Err("--budget needs a budgets file path".to_string());
            }
            budget = Some(path.to_string());
        } else {
            rest.push(args[ix].clone());
        }
        ix += 1;
    }
    Ok((budget, rest))
}

/// Reads and parses a budgets file.
pub fn load(path: &str) -> Result<Budgets, String> {
    let text = fs::read_to_string(path).map_err(|error| format!("cannot read budgets file {path}: {error}"))?;
    parse(&text)
}

/// Parses a flat JSON object of bench names to limits in microseconds.
pub fn parse(text: &str) -> Result<Budgets, String> {
    let mut parser = Parser { chars: text.chars().collect(), ix: 0 };
    parser.skip_ws();
    parser.expect('{')?;
    let mut limits: BTreeMap<String, u64> = BTreeMap::new();
    parser.skip_ws();
    if !parser.eat('}') {
        loop {
            parser.skip_ws();
            let name = parser.string()?;
            parser.skip_ws();
            parser.expect(':')?;
            parser.skip_ws();
            let limit = parser.number()?;
            limits.insert(name, limit);
            parser.skip_ws();
            if parser.eat('}') {
                break;
            }
            parser.expect(',')?;
        }
    }
    parser.skip_ws();
    if parser.ix != parser.chars.len() {
        return Err("unexpected text after the budgets object".to_string());
    }
    Ok(Budgets { limits })
}

impl Budgets {
    /// Prints one line per budgeted bench and reports whether every one passed.
    /// A budgeted bench that did not run fails, so a renamed bench cannot pass silently.
    pub fn check(&self, medians: &[(String, f64)]) -> bool {
        let mut passed = true;
        for (name, limit) in &self.limits {
            match medians.iter().find(|(run, _)| run == name) {
                Some((_, median)) => {
                    let share = if *limit > 0 { median / *limit as f64 * 100.0 } else { 100.0 };
                    let verdict = if *median > *limit as f64 { "over limit" } else { "within limit" };
                    passed = passed && *median <= *limit as f64;
                    println!("budget {name}: median {median:.1} us, limit {limit} us, {share:.1}% of limit, {verdict}");
                }
                None => {
                    passed = false;
                    println!("budget {name}: not run, limit {limit} us, not run");
                }
            }
        }
        passed
    }
}

struct Parser {
    chars: Vec<char>,
    ix: usize,
}

impl Parser {
    fn skip_ws(&mut self) {
        while self.chars.get(self.ix).is_some_and(|c| c.is_whitespace()) {
            self.ix += 1;
        }
    }

    fn eat(&mut self, want: char) -> bool {
        if self.chars.get(self.ix) == Some(&want) {
            self.ix += 1;
            return true;
        }
        false
    }

    fn expect(&mut self, want: char) -> Result<(), String> {
        if self.eat(want) {
            return Ok(());
        }
        Err(format!("expected '{want}' in budgets file"))
    }

    fn string(&mut self) -> Result<String, String> {
        if !self.eat('"') {
            return Err("expected a bench name in quotes in budgets file".to_string());
        }
        let mut out = String::new();
        loop {
            let Some(c) = self.chars.get(self.ix).copied() else {
                return Err("unterminated bench name in budgets file".to_string());
            };
            self.ix += 1;
            if c == '"' {
                return Ok(out);
            }
            if c != '\\' {
                out.push(c);
                continue;
            }
            let Some(escaped) = self.chars.get(self.ix).copied() else {
                return Err("unterminated bench name in budgets file".to_string());
            };
            self.ix += 1;
            match escaped {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                'u' => {
                    let mut value: u32 = 0;
                    for _ in 0..4 {
                        let Some(digit) = self.chars.get(self.ix).and_then(|c| c.to_digit(16)) else {
                            return Err("bad unicode escape in budgets file".to_string());
                        };
                        self.ix += 1;
                        value = value * 16 + digit;
                    }
                    out.push(char::from_u32(value).unwrap_or('\u{fffd}'));
                }
                other => out.push(other),
            }
        }
    }

    fn number(&mut self) -> Result<u64, String> {
        let start = self.ix;
        while self.chars.get(self.ix).is_some_and(|c| c.is_ascii_digit() || matches!(c, '.' | 'e' | 'E' | '+' | '-')) {
            self.ix += 1;
        }
        if self.ix == start {
            return Err("expected a limit in microseconds in budgets file".to_string());
        }
        let token: String = self.chars[start..self.ix].iter().collect();
        let value: f64 = token.parse().map_err(|_| format!("bad limit {token} in budgets file"))?;
        if !value.is_finite() || value < 0.0 {
            return Err(format!("bad limit {token} in budgets file"));
        }
        Ok(value.round() as u64)
    }
}
