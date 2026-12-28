//! Comparing lines and words, for showing each side as a change from the common ancestor.

use std::ops::Range;

/// Beyond this many differences the middle of two texts counts as replaced, so odd files stay quick.
const MOST_EDITS: usize = 1500;
/// Lines of unchanged text kept around a change.
const CONTEXT: usize = 3;
/// Lines looked at around a conflict when its place in the common ancestor is worked out.
const AROUND: usize = 40;
const SLIDE: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RowKind {
    Same,
    Removed,
    Added,
    /// This many unchanged lines are left out.
    Gap(usize),
}

/// One line of a side shown as a change from the common ancestor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub kind: RowKind,
    pub text: String,
    /// The words that differ from the line's counterpart.
    pub marks: Vec<Range<usize>>,
    /// The line's index in the old lines and in the new lines given.
    pub old: Option<usize>,
    pub new: Option<usize>,
}

/// Pairs of equal items in order: the longest list of them that a shortest edit leaves.
pub fn matches<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    let front = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let (a_rest, b_rest) = (&a[front..], &b[front..]);
    let back = a_rest.iter().rev().zip(b_rest.iter().rev()).take_while(|(x, y)| x == y).count();
    let (a_mid, b_mid) = (&a_rest[..a_rest.len() - back], &b_rest[..b_rest.len() - back]);
    let mut pairs: Vec<(usize, usize)> = (0..front).map(|ix| (ix, ix)).collect();
    pairs.extend(middle(a_mid, b_mid).into_iter().map(|(x, y)| (x + front, y + front)));
    pairs.extend((0..back).map(|ix| (a.len() - back + ix, b.len() - back + ix)));
    pairs
}

fn middle<T: PartialEq>(a: &[T], b: &[T]) -> Vec<(usize, usize)> {
    if a.is_empty() || b.is_empty() {
        return Vec::new();
    }
    let (n, m) = (a.len() as isize, b.len() as isize);
    let most = (a.len() + b.len()).min(MOST_EDITS) as isize;
    let mut reach = vec![0isize; (2 * most + 3) as usize];
    let at = |k: isize| (k + most + 1) as usize;
    let mut trace: Vec<Vec<isize>> = Vec::new();
    for edits in 0..=most {
        trace.push(reach[at(-edits - 1)..=at(edits + 1)].to_vec());
        for k in (-edits..=edits).step_by(2) {
            let down = k == -edits || (k != edits && reach[at(k - 1)] < reach[at(k + 1)]);
            let mut x = if down { reach[at(k + 1)] } else { reach[at(k - 1)] + 1 };
            while x < n && x - k < m && x >= 0 && x - k >= 0 && a[x as usize] == b[(x - k) as usize] {
                x += 1;
            }
            reach[at(k)] = x;
            if x >= n && x - k >= m {
                return walk_back(&trace, n, m);
            }
        }
    }
    Vec::new()
}

fn walk_back(trace: &[Vec<isize>], n: isize, m: isize) -> Vec<(usize, usize)> {
    let mut pairs = Vec::new();
    let (mut x, mut y) = (n, m);
    for (edits, reach) in trace.iter().enumerate().rev() {
        let edits = edits as isize;
        let get = |k: isize| reach[(k + edits + 1) as usize];
        let k = x - y;
        let down = k == -edits || (k != edits && get(k - 1) < get(k + 1));
        let before = if down { k + 1 } else { k - 1 };
        let (from_x, from_y) = if edits == 0 { (0, 0) } else { (get(before), get(before) - before) };
        while x > from_x && y > from_y {
            (x, y) = (x - 1, y - 1);
            pairs.push((x as usize, y as usize));
        }
        (x, y) = (from_x, from_y);
    }
    pairs.reverse();
    pairs
}

/// Splits code into words, runs of spaces and single signs.
pub fn words(text: &str) -> Vec<Range<usize>> {
    #[derive(PartialEq, Clone, Copy)]
    enum Class {
        Word,
        Space,
        Sign,
    }
    let class = |c: char| match c {
        c if c.is_alphanumeric() || c == '_' => Class::Word,
        c if c.is_whitespace() => Class::Space,
        _ => Class::Sign,
    };
    let mut found: Vec<(Class, Range<usize>)> = Vec::new();
    for (at, c) in text.char_indices() {
        let (kind, end) = (class(c), at + c.len_utf8());
        match found.last_mut() {
            Some((last, range)) if *last == kind && kind != Class::Sign => range.end = end,
            _ => found.push((kind, at..end)),
        }
    }
    found.into_iter().map(|(_, range)| range).collect()
}

/// The words of each line that the other does not have, or nothing when the lines have too little in common.
fn word_marks(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let (a, b) = (words(old), words(new));
    if a.len() > 600 || b.len() > 600 {
        return Default::default();
    }
    let a_words: Vec<&str> = a.iter().map(|range| &old[range.clone()]).collect();
    let b_words: Vec<&str> = b.iter().map(|range| &new[range.clone()]).collect();
    let pairs = matches(&a_words, &b_words);
    let shared: usize = pairs.iter().map(|&(x, _)| a_words[x].trim().len()).sum();
    let longest = [old, new].map(|line| line.split_whitespace().map(str::len).sum::<usize>());
    if shared * 5 < longest[0].min(longest[1]) * 2 {
        return Default::default();
    }
    let left = |ranges: &[Range<usize>], used: &dyn Fn(usize) -> bool| {
        let mut marks: Vec<Range<usize>> = Vec::new();
        for (ix, range) in ranges.iter().enumerate().filter(|(ix, _)| !used(*ix)) {
            match marks.last_mut() {
                Some(last) if last.end == range.start => last.end = range.end,
                _ => marks.push(ranges[ix].clone()),
            }
        }
        marks
    };
    (
        left(&a, &|ix| pairs.binary_search_by_key(&ix, |pair| pair.0).is_ok()),
        left(&b, &|ix| pairs.binary_search_by_key(&ix, |pair| pair.1).is_ok()),
    )
}

/// The new lines as a change from the old ones. Unchanged lines far from any change are folded.
pub fn change(old: &[&str], new: &[&str]) -> Vec<Row> {
    let mut rows: Vec<Row> = Vec::new();
    let (mut x, mut y) = (0, 0);
    let plain = |kind, text: &str, old, new| Row { kind, text: text.to_owned(), marks: Vec::new(), old, new };
    for (next_x, next_y) in matches(old, new).into_iter().chain([(old.len(), new.len())]) {
        let (removed, added) = (x..next_x, y..next_y);
        let marks: Vec<_> = removed.clone().zip(added.clone()).map(|(a, b)| word_marks(old[a], new[b])).collect();
        rows.extend(removed.enumerate().map(|(ix, line)| Row {
            marks: marks.get(ix).map(|pair| pair.0.clone()).unwrap_or_default(),
            ..plain(RowKind::Removed, old[line], Some(line), None)
        }));
        rows.extend(added.enumerate().map(|(ix, line)| Row {
            marks: marks.get(ix).map(|pair| pair.1.clone()).unwrap_or_default(),
            ..plain(RowKind::Added, new[line], None, Some(line))
        }));
        if next_x < old.len() && next_y < new.len() {
            rows.push(plain(RowKind::Same, new[next_y], Some(next_x), Some(next_y)));
        }
        (x, y) = (next_x + 1, next_y + 1);
    }
    fold(rows)
}

fn fold(rows: Vec<Row>) -> Vec<Row> {
    let changed: Vec<usize> =
        rows.iter().enumerate().filter(|(_, row)| row.kind != RowKind::Same).map(|(ix, _)| ix).collect();
    let near = |ix: usize| {
        let after = changed.partition_point(|&at| at < ix);
        changed.get(after).is_some_and(|at| at - ix <= CONTEXT)
            || after.checked_sub(1).is_some_and(|before| ix - changed[before] <= CONTEXT)
    };
    let mut kept: Vec<Row> = Vec::new();
    for (ix, row) in rows.into_iter().enumerate() {
        if near(ix) {
            kept.push(row);
            continue;
        }
        match kept.last_mut() {
            Some(Row { kind: RowKind::Gap(count), .. }) => *count += 1,
            _ => kept.push(Row {
                kind: RowKind::Gap(1),
                text: String::new(),
                marks: Vec::new(),
                old: row.old,
                new: row.new,
            }),
        }
    }
    kept
}

/// Where the lines `range` of `from` sit in `to`, which is nearly the same text. Nothing when they are not there.
pub fn locate(from: &[&str], range: Range<usize>, to: &[&str], pairs: &[(usize, usize)]) -> Option<usize> {
    let before = pairs.partition_point(|pair| pair.0 < range.start);
    let expected = before.checked_sub(1).map_or(0, |ix| pairs[ix].1 + 1);
    let wanted = &from[range];
    let fits = |at: usize| to.get(at..at + wanted.len()) == Some(wanted);
    if fits(expected) {
        return Some(expected);
    }
    (0..to.len()).filter(|&at| fits(at)).min_by_key(|at| at.abs_diff(expected))
}

/// Finds which lines of the common ancestor a conflict replaced, from where it sits on both sides.
/// Of all cuts of the ancestor it takes the one that leaves the most lines matched.
pub fn ancestor(base: &[&str], sides: [(&[&str], Range<usize>); 2]) -> Range<usize> {
    let guess = sides.clone().map(|(side, range)| {
        let pairs = matches(side, base);
        let before = pairs.partition_point(|pair| pair.0 < range.start);
        let low = before.checked_sub(1).map_or(0, |ix| pairs[ix].1 + 1);
        let after = pairs.partition_point(|pair| pair.0 < range.end);
        low..pairs.get(after).map_or(base.len(), |pair| pair.1).max(low)
    });
    let (low, high) = (guess[0].start.min(guess[1].start), guess[0].end.max(guess[1].end));
    if high - low > 200 || sides.iter().any(|(_, range)| range.len() > 400) {
        return low..high;
    }
    let (from, to) = (low.saturating_sub(SLIDE), (high + SLIDE).min(base.len()));
    let (first, last) = (from.saturating_sub(AROUND), (to + AROUND).min(base.len()));
    let mut total = vec![vec![0usize; to - from + 1]; to - from + 1];
    for (side, range) in sides {
        let before = &side[range.start.saturating_sub(AROUND)..range.start];
        let after = &side[range.end..(range.end + AROUND).min(side.len())];
        let ahead = common(base[first..to].iter(), before.iter());
        let behind = common(base[from..last].iter().rev(), after.iter().rev());
        for start in from..=to {
            let inside = common(base[start..to].iter(), side[range.clone()].iter());
            for end in start..=to {
                total[start - from][end - from] += ahead[start - first] + behind[last - end] + inside[end - start];
            }
        }
    }
    let cuts = (from..=to).flat_map(|start| (start..=to).map(move |end| start..end));
    cuts.max_by_key(|cut| (total[cut.start - from][cut.end - from], cut.len())).unwrap_or(low..high)
}

/// For every prefix of `a`, how many lines it has in common with all of `b`, in order.
fn common<'a>(a: impl Iterator<Item = &'a &'a str>, b: impl Iterator<Item = &'a &'a str>) -> Vec<usize> {
    let b: Vec<&&str> = b.collect();
    let mut row = vec![0usize; b.len() + 1];
    let mut found = vec![0];
    for line in a {
        let mut corner = 0;
        for (ix, other) in b.iter().enumerate() {
            let above = row[ix + 1];
            row[ix + 1] = if line == *other { corner + 1 } else { above.max(row[ix]) };
            corner = above;
        }
        found.push(row[b.len()]);
    }
    found
}
