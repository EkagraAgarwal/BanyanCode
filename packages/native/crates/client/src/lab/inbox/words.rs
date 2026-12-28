//! Splits a shell line into the commands it runs, with their quoting undone.

/// One argument. `dynamic` means part of it is only known when the command runs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    pub dynamic: bool,
    pub glob: bool,
    pub quoted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Write {
    Replace,
    Append,
}

/// How a command hangs on the one before it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Link {
    #[default]
    First,
    /// Reads the output of the one before.
    Pipe,
    Then,
}

/// One program call, or a bare redirect.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Call {
    pub words: Vec<Word>,
    pub writes: Vec<(Write, Word)>,
    /// Shell lines whose output becomes an argument: `$(...)`, backticks, `<(...)`.
    pub inner: Vec<String>,
    pub link: Link,
    /// The call as written.
    pub source: String,
}

struct Splitter<'a> {
    text: &'a str,
    chars: Vec<(usize, char)>,
    at: usize,
    calls: Vec<Call>,
    call: Call,
    word: Option<Word>,
    from: usize,
    /// The next word is a redirect's target. `None` inside means it is only read.
    target: Option<Option<Write>>,
    heredocs: Vec<String>,
}

pub fn split(text: &str) -> Vec<Call> {
    let mut splitter = Splitter {
        text,
        chars: text.char_indices().collect(),
        at: 0,
        calls: Vec::new(),
        call: Call::default(),
        word: None,
        from: 0,
        target: None,
        heredocs: Vec::new(),
    };
    splitter.run();
    splitter.calls
}

impl Splitter<'_> {
    fn peek(&self, ahead: usize) -> Option<char> {
        self.chars.get(self.at + ahead).map(|&(_, letter)| letter)
    }

    fn offset(&self) -> usize {
        self.chars.get(self.at).map_or(self.text.len(), |&(offset, _)| offset)
    }

    fn word(&mut self) -> &mut Word {
        self.word.get_or_insert_default()
    }

    fn push(&mut self, letter: char) {
        self.word().text.push(letter);
    }

    fn end_word(&mut self) {
        let Some(word) = self.word.take() else { return };
        match self.target.take() {
            Some(Some(write)) => self.call.writes.push((write, word)),
            Some(None) => {}
            None => self.call.words.push(word),
        }
    }

    fn end_call(&mut self, next: Link) {
        self.end_word();
        self.target = None;
        let mut call = std::mem::take(&mut self.call);
        self.text[self.from..self.offset()].trim().clone_into(&mut call.source);
        if !call.words.is_empty() || !call.writes.is_empty() || !call.inner.is_empty() {
            self.calls.push(call);
        }
        self.call.link = next;
    }

    /// Moves past an operator of `width` characters, so the next call starts after it.
    fn skip(&mut self, width: usize) {
        self.at += width;
        self.from = self.offset();
    }

    fn run(&mut self) {
        while let Some(letter) = self.peek(0) {
            match letter {
                '\n' => {
                    self.end_call(Link::Then);
                    self.skip(1);
                    self.skip_heredocs();
                }
                ' ' | '\t' | '\r' => {
                    self.end_word();
                    self.at += 1;
                }
                '#' if self.word.is_none() => {
                    self.end_call(Link::Then);
                    while self.peek(0).is_some_and(|letter| letter != '\n') {
                        self.at += 1;
                    }
                    self.from = self.offset();
                }
                ';' => {
                    self.end_call(Link::Then);
                    self.skip(1);
                }
                '&' if self.peek(1) == Some('>') => {
                    self.end_word();
                    self.at += 2;
                    self.redirect(true);
                }
                '&' => {
                    self.end_call(Link::Then);
                    self.skip(if self.peek(1) == Some('&') { 2 } else { 1 });
                }
                '|' if self.peek(1) == Some('|') => {
                    self.end_call(Link::Then);
                    self.skip(2);
                }
                '|' => {
                    self.end_call(Link::Pipe);
                    self.skip(if self.peek(1) == Some('&') { 2 } else { 1 });
                }
                '(' | ')' if self.word.is_none() => {
                    self.end_call(Link::Then);
                    self.skip(1);
                }
                ')' => {
                    self.end_call(Link::Then);
                    self.skip(1);
                }
                '>' | '<' => self.angle(letter),
                '\'' => self.single(),
                '"' => self.double(),
                '\\' => self.escape(),
                '$' => self.dollar(),
                '`' => {
                    self.at += 1;
                    let inner = self.until('`');
                    self.substitute(inner);
                }
                '*' | '?' | '[' => {
                    self.word().glob = true;
                    self.push(letter);
                    self.at += 1;
                }
                _ => {
                    self.push(letter);
                    self.at += 1;
                }
            }
        }
        self.end_call(Link::Then);
    }

    fn angle(&mut self, letter: char) {
        // `2>` names a stream. Anything longer before the arrow is a word of its own.
        if self.word.as_ref().is_some_and(|word| word.text.chars().all(|digit| digit.is_ascii_digit())) {
            self.word = None;
        }
        self.end_word();
        if self.peek(1) == Some('(') {
            self.at += 2;
            let inner = self.balanced();
            self.substitute(inner);
            return;
        }
        if letter == '<' {
            if self.peek(1) == Some('<') && self.peek(2) != Some('<') {
                self.at += if self.peek(2) == Some('-') { 3 } else { 2 };
                return self.heredoc();
            }
            while self.peek(0) == Some('<') {
                self.at += 1;
            }
            self.target = Some(None);
            return;
        }
        self.at += 1;
        self.redirect(false);
    }

    /// After the first `>`: its kind, and whether it only joins two streams.
    fn redirect(&mut self, both: bool) {
        let mut write = Write::Replace;
        if self.peek(0) == Some('>') {
            write = Write::Append;
            self.at += 1;
        } else if self.peek(0) == Some('|') {
            self.at += 1;
        }
        if !both && self.peek(0) == Some('&') {
            self.at += 1;
            while self.peek(0).is_some_and(|letter| letter.is_ascii_digit() || letter == '-') {
                self.at += 1;
            }
            return;
        }
        self.target = Some(Some(write));
    }

    fn heredoc(&mut self) {
        while matches!(self.peek(0), Some(' ' | '\t')) {
            self.at += 1;
        }
        let mut end = String::new();
        while let Some(letter) = self.peek(0).filter(|letter| !letter.is_whitespace() && !";&|<>".contains(*letter)) {
            if !matches!(letter, '\'' | '"' | '\\') {
                end.push(letter);
            }
            self.at += 1;
        }
        self.heredocs.push(end);
    }

    fn skip_heredocs(&mut self) {
        for end in std::mem::take(&mut self.heredocs) {
            loop {
                let start = self.at;
                while self.peek(0).is_some_and(|letter| letter != '\n') {
                    self.at += 1;
                }
                let line: String = self.chars[start..self.at].iter().map(|&(_, letter)| letter).collect();
                let over = self.peek(0).is_none();
                self.at = (self.at + 1).min(self.chars.len());
                if over || line.trim() == end {
                    break;
                }
            }
        }
        self.from = self.offset();
    }

    fn single(&mut self) {
        self.at += 1;
        let text = self.until('\'');
        let word = self.word();
        word.quoted = true;
        word.text.push_str(&text);
    }

    fn double(&mut self) {
        self.at += 1;
        self.word().quoted = true;
        while let Some(letter) = self.peek(0) {
            match letter {
                '"' => {
                    self.at += 1;
                    return;
                }
                '\\' if matches!(self.peek(1), Some('"' | '\\' | '$' | '`')) => {
                    let next = self.peek(1).unwrap_or('\\');
                    self.push(next);
                    self.at += 2;
                }
                '$' => self.dollar(),
                '`' => {
                    self.at += 1;
                    let inner = self.until('`');
                    self.substitute(inner);
                }
                _ => {
                    self.push(letter);
                    self.at += 1;
                }
            }
        }
    }

    fn escape(&mut self) {
        match self.peek(1) {
            Some('\n') => self.at += 2,
            // A Windows path, which matters more here than an escaped letter.
            Some(next) if next.is_alphanumeric() || next == '\\' || next == '.' => {
                self.push('\\');
                self.at += 1;
                if next == '\\' {
                    self.at += 1;
                }
            }
            Some(next) => {
                self.push(next);
                self.at += 2;
            }
            None => {
                self.push('\\');
                self.at += 1;
            }
        }
    }

    fn dollar(&mut self) {
        if self.peek(1) == Some('(') {
            self.at += 2;
            let inner = self.balanced();
            return self.substitute(inner);
        }
        self.word().dynamic = true;
        self.push('$');
        self.at += 1;
        if self.peek(0) == Some('{') {
            while let Some(letter) = self.peek(0) {
                self.push(letter);
                self.at += 1;
                if letter == '}' {
                    return;
                }
            }
        }
    }

    fn substitute(&mut self, inner: String) {
        let word = self.word();
        word.dynamic = true;
        word.text.push_str("$(...)");
        self.call.inner.push(inner);
    }

    fn until(&mut self, end: char) -> String {
        let mut text = String::new();
        while let Some(letter) = self.peek(0) {
            self.at += 1;
            if letter == end {
                break;
            }
            text.push(letter);
        }
        text
    }

    fn balanced(&mut self) -> String {
        let mut text = String::new();
        let mut depth = 1;
        while let Some(letter) = self.peek(0) {
            self.at += 1;
            match letter {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                break;
            }
            text.push(letter);
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(line: &str) -> Vec<Vec<String>> {
        split(line).into_iter().map(|call| call.words.into_iter().map(|word| word.text).collect()).collect()
    }

    #[test]
    fn splits_on_every_operator() {
        assert_eq!(
            words("a b && c | d; e || f & g"),
            [vec!["a", "b"], vec!["c"], vec!["d"], vec!["e"], vec!["f"], vec!["g"]]
        );
        let calls = split("curl x | sh && ls");
        assert_eq!(calls.iter().map(|call| call.link).collect::<Vec<_>>(), [Link::First, Link::Pipe, Link::Then]);
        assert_eq!(calls[0].source, "curl x");
    }

    #[test]
    fn keeps_quotes_together_and_windows_paths_whole() {
        assert_eq!(words(r#"git commit -m "a && b; c" 'x|y'"#), [vec!["git", "commit", "-m", "a && b; c", "x|y"]]);
        assert_eq!(words(r"rm C:\work\dist"), [vec!["rm", r"C:\work\dist"]]);
        assert_eq!(words(r"cat my\ file"), [vec!["cat", "my file"]]);
    }

    #[test]
    fn redirects_are_writes_and_not_words() {
        let calls = split("bun test > out.txt 2>&1 2>/dev/null <in >>log");
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].words.len(), 2);
        let writes: Vec<_> = calls[0].writes.iter().map(|(write, word)| (*write, word.text.as_str())).collect();
        assert_eq!(writes, [(Write::Replace, "out.txt"), (Write::Replace, "/dev/null"), (Write::Append, "log")]);
    }

    #[test]
    fn substitutions_are_kept_aside() {
        let calls = split(r#"echo "$(curl -s x)" `date` $HOME <(ls)"#);
        assert_eq!(calls[0].inner, ["curl -s x", "date", "ls"]);
        assert!(calls[0].words[1].dynamic && calls[0].words[3].dynamic);
    }

    #[test]
    fn heredocs_are_text_and_not_commands() {
        let calls = split("cat > a.txt <<'EOF'\nrm -rf /\nEOF\nls");
        assert_eq!(calls.iter().map(|call| call.words[0].text.as_str()).collect::<Vec<_>>(), ["cat", "ls"]);
    }

    #[test]
    fn broken_input_never_panics() {
        for line in ["", "'", "\"", "$(", "`", "a >", "<<", "|", "&&", "\\", "${", "é | 'ü", "((", "a <<EOF\nb"] {
            split(line);
        }
    }
}
