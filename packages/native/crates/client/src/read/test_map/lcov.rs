//! Reads an lcov coverage file, the form most test runners can write.

use std::collections::{BTreeMap, HashMap};

/// How often each line ran, per file as the coverage file names it.
pub type Lines = HashMap<String, BTreeMap<u32, u64>>;

pub fn parse(text: &str) -> Lines {
    let mut files = Lines::new();
    let mut open: Option<String> = None;
    for line in text.lines().map(str::trim) {
        if let Some(path) = line.strip_prefix("SF:") {
            let path = path.replace('\\', "/");
            files.entry(path.clone()).or_default();
            open = Some(path);
            continue;
        }
        if line == "end_of_record" {
            open = None;
            continue;
        }
        let Some(rest) = line.strip_prefix("DA:") else { continue };
        let mut parts = rest.split(',');
        let number = parts.next().and_then(|part| part.parse::<u32>().ok());
        let count = parts.next().and_then(|part| part.parse::<u64>().ok());
        let (Some(number), Some(count)) = (number, count) else { continue };
        let Some(lines) = open.as_ref().and_then(|path| files.get_mut(path)) else { continue };
        // Several suites may report the same file.
        *lines.entry(number).or_default() += count;
    }
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_up_records_and_skips_what_it_cannot_read() {
        let text = "TN:\nSF:src\\a.ts\nFN:1,go\nDA:1,2\nDA:2,0\nDA:x,1\nDA:9\nend_of_record\nDA:5,5\nSF:src/a.ts\nDA:2,3,abc\nend_of_record\n";
        let files = parse(text);
        assert_eq!(files.len(), 1);
        assert_eq!(files["src/a.ts"], BTreeMap::from([(1, 2), (2, 3)]));
    }
}
