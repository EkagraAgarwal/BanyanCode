//! A guided tour of a code base, worked out from which file uses which.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

use super::atlas::{Atlas, Link, is_test};

/// Rows shown at one stop.
const ROWS: usize = 6;
/// Files on the reading list.
const READING: usize = 5;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tour {
    pub stops: Vec<Stop>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Land,
    Start,
    Layers,
    Leaned,
    Knots,
    Unused,
    Risk,
    Reading,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub kind: Kind,
    pub title: &'static str,
    /// Plain sentences.
    pub text: Vec<String>,
    pub rows: Vec<Row>,
    /// Files this stop is about, with their share from 0 (first, strongest) to 1.
    pub lit: Vec<(u32, f32)>,
    /// `from` uses `to`. For the reading list, the order to read in.
    pub lines: Vec<(u32, u32)>,
}

/// A file or folder named at a stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: String,
    pub note: String,
    pub files: Vec<u32>,
}

/// How often a file changed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Churn {
    pub commits: u32,
    pub lines: u32,
}

/// Which file uses which, both ways round.
struct Net {
    uses: Vec<Vec<u32>>,
    used: Vec<Vec<u32>>,
    test: Vec<bool>,
}

impl Net {
    fn new(atlas: &Atlas) -> Self {
        let count = atlas.files.len();
        let (mut uses, mut used) = (vec![Vec::new(); count], vec![Vec::new(); count]);
        for link in &atlas.links {
            uses[link.from as usize].push(link.to);
            used[link.to as usize].push(link.from);
        }
        Self { uses, used, test: atlas.files.iter().map(|file| is_test(&file.path)).collect() }
    }

    fn own(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.test.len() as u32).filter(|ix| !self.test[*ix as usize])
    }
}

/// Every file that can be reached, with the number of steps, nearest first. The start is not included.
fn reach(next: &[Vec<u32>], from: u32) -> Vec<(u32, u32)> {
    let mut seen = vec![false; next.len()];
    seen[from as usize] = true;
    let mut found = Vec::new();
    let mut queue = VecDeque::from([(from, 0)]);
    while let Some((at, steps)) = queue.pop_front() {
        for &to in &next[at as usize] {
            if !std::mem::replace(&mut seen[to as usize], true) {
                found.push((to, steps + 1));
                queue.push_back((to, steps + 1));
            }
        }
    }
    found
}

/// Groups of files that use each other in a circle, found with Tarjan's algorithm. A group comes after
/// every group it uses. Kept off the call stack, because chains of files can be long.
pub fn components(uses: &[Vec<u32>]) -> Vec<Vec<u32>> {
    const NEW: u32 = u32::MAX;
    let count = uses.len();
    let (mut order, mut low, mut on) = (vec![NEW; count], vec![0; count], vec![false; count]);
    let (mut next, mut stack, mut groups) = (0, Vec::new(), Vec::new());
    for root in 0..count as u32 {
        if order[root as usize] != NEW {
            continue;
        }
        let mut work = vec![(root, 0usize)];
        while let Some((at, step)) = work.pop() {
            let ix = at as usize;
            if step == 0 {
                (order[ix], low[ix], on[ix]) = (next, next, true);
                next += 1;
                stack.push(at);
            } else {
                low[ix] = low[ix].min(low[uses[ix][step - 1] as usize]);
            }
            let mut down = None;
            for (offset, &to) in uses[ix][step..].iter().enumerate() {
                if order[to as usize] == NEW {
                    down = Some((to, step + offset + 1));
                    break;
                }
                if on[to as usize] {
                    low[ix] = low[ix].min(order[to as usize]);
                }
            }
            if let Some((to, step)) = down {
                work.push((at, step));
                work.push((to, 0));
                continue;
            }
            if low[ix] == order[ix] {
                let mut group = Vec::new();
                while let Some(member) = stack.pop() {
                    on[member as usize] = false;
                    group.push(member);
                    if member == at {
                        break;
                    }
                }
                group.sort_unstable();
                groups.push(group);
            }
        }
    }
    groups
}

/// Steps from each file down to the bottom, along the longest way. Files in one circle share a depth.
fn depths(uses: &[Vec<u32>], groups: &[Vec<u32>]) -> Vec<u32> {
    let mut depth = vec![0; uses.len()];
    let mut own = vec![0; uses.len()];
    for (ix, group) in groups.iter().enumerate() {
        group.iter().for_each(|file| own[*file as usize] = ix);
    }
    for (ix, group) in groups.iter().enumerate() {
        let below = group.iter().flat_map(|file| &uses[*file as usize]).filter(|to| own[**to as usize] != ix);
        let level = below.map(|to| depth[*to as usize] + 1).max().unwrap_or(0);
        group.iter().for_each(|file| depth[*file as usize] = level);
    }
    depth
}

/// The shortest way from a file through its circle back to itself, starting and ending with it.
fn loop_through(uses: &[Vec<u32>], group: &HashSet<u32>, start: u32) -> Option<Vec<u32>> {
    let mut came: HashMap<u32, u32> = HashMap::new();
    let mut queue = VecDeque::from([start]);
    while let Some(at) = queue.pop_front() {
        for &to in uses[at as usize].iter().filter(|to| group.contains(to)) {
            if to == start {
                let mut path = vec![start, at];
                while let Some(last) = path.last().copied().filter(|last| *last != start) {
                    path.push(*came.get(&last)?);
                }
                path.reverse();
                return Some(path);
            }
            if let Entry::Vacant(slot) = came.entry(to) {
                slot.insert(at);
                queue.push_back(to);
            }
        }
    }
    None
}

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn folder(path: &str) -> &str {
    path.rsplit_once('/').map_or("(top folder)", |(folder, _)| folder)
}

/// A folder of things people start by hand.
fn is_script(path: &str) -> bool {
    let kept = |part: &str| matches!(part, "bin" | "cmd" | "scripts" | "script" | "examples" | "benches");
    path.to_lowercase().split('/').rev().skip(1).any(kept)
}

/// Whether a file has the name of something that is started or loaded by a tool, not by another file.
fn starts_by_name(path: &str) -> bool {
    let lower = path.to_lowercase();
    let stem = name(&lower).split('.').next().unwrap_or_default();
    let named = ["main", "index", "server", "cli", "app", "lib", "mod", "start", "run", "setup", "build", "__main__"];
    named.contains(&stem) || lower.contains(".config.") || is_script(path)
}

fn count(many: usize, one: &str) -> String {
    let digits = many.to_string();
    let mut text = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    match (many, one.strip_suffix('y')) {
        (1, _) => format!("{text} {one}"),
        (_, Some(stem)) => format!("{text} {stem}ies"),
        _ => format!("{text} {one}s"),
    }
}

fn lean(many: usize) -> String {
    format!("{} {}", count(many, "file"), if many == 1 { "leans" } else { "lean" })
}

fn is(many: usize) -> &'static str {
    if many == 1 { "is" } else { "are" }
}

impl Tour {
    /// `churn` holds one entry per file, or is empty without a git history.
    pub fn new(atlas: &Atlas, churn: &[Option<Churn>]) -> Self {
        let net = Net::new(atlas);
        let groups = components(&net.uses);
        let depth = depths(&net.uses, &groups);
        let starts = starts(atlas, &net);
        let stops = [
            land(atlas, &net),
            start(atlas, &net, &starts),
            layers(atlas, &net, &depth),
            leaned(atlas, &net),
            knots(atlas, &net, groups),
            unused(atlas, &net, &starts),
            risk(atlas, &net, churn),
            reading(atlas, &net, &starts, &depth),
        ];
        Self { stops: stops.into_iter().flatten().collect() }
    }

    pub fn markdown(&self) -> String {
        let mut text = String::from("# Tour of the code\n");
        for (ix, stop) in self.stops.iter().enumerate() {
            text += &format!("\n## {}. {}\n\n{}\n", ix + 1, stop.title, stop.text.join(" "));
            if !stop.rows.is_empty() {
                text.push('\n');
            }
            let numbered = stop.kind == Kind::Reading;
            for (ix, row) in stop.rows.iter().enumerate() {
                let mark = if numbered { format!("{}.", ix + 1) } else { "-".to_owned() };
                text += &format!("{mark} `{}`: {}\n", row.name, row.note);
            }
        }
        text
    }
}

fn row(atlas: &Atlas, file: u32, note: String) -> Row {
    Row { name: atlas.files[file as usize].path.clone(), note, files: vec![file] }
}

fn folders(atlas: &Atlas, files: impl Iterator<Item = u32>) -> Vec<(&str, Vec<u32>)> {
    let mut folders: BTreeMap<&str, Vec<u32>> = BTreeMap::new();
    for file in files {
        folders.entry(folder(&atlas.files[file as usize].path)).or_default().push(file);
    }
    let mut folders: Vec<_> = folders.into_iter().collect();
    folders.sort_by_key(|(_, files)| std::cmp::Reverse(files.len()));
    folders
}

fn land(atlas: &Atlas, net: &Net) -> Option<Stop> {
    let all = folders(atlas, 0..atlas.files.len() as u32);
    let (biggest, members) = all.first()?;
    let tests = net.test.iter().filter(|test| **test).count();
    let mut text = vec![
        format!(
            "This project has {} in {}, joined by {}.",
            count(atlas.files.len(), "file"),
            count(all.len(), "folder"),
            count(atlas.links.len(), "link"),
        ),
        format!("The biggest folder is {biggest} with {}.", count(members.len(), "file")),
    ];
    if tests > 0 {
        text.push(format!("{} {} tests.", count(tests, "file"), is(tests)));
    }
    Some(Stop {
        kind: Kind::Land,
        title: "The lay of the land",
        text,
        rows: all
            .iter()
            .take(ROWS)
            .map(|(folder, files)| Row {
                name: (*folder).to_owned(),
                note: count(files.len(), "file"),
                files: files.clone(),
            })
            .collect(),
        lit: members.iter().map(|file| (*file, 0.0)).collect(),
        lines: Vec::new(),
    })
}

/// Files that seem to be started from outside, with how many files each one reaches, most first.
fn starts(atlas: &Atlas, net: &Net) -> Vec<(u32, usize)> {
    let enough = (atlas.files.len() / 10).max(3);
    let mut starts: Vec<(u32, usize)> = net
        .own()
        .filter(|file| !net.uses[*file as usize].is_empty())
        .filter(|file| net.used[*file as usize].iter().all(|user| net.test[*user as usize]))
        .map(|file| (file, reach(&net.uses, file).len()))
        .filter(|(file, reach)| *reach >= enough || starts_by_name(&atlas.files[*file as usize].path))
        .collect();
    starts.sort_by_key(|(file, reach)| {
        let path = &atlas.files[*file as usize].path;
        (std::cmp::Reverse(*reach), !starts_by_name(path), path)
    });
    starts
}

fn start(atlas: &Atlas, net: &Net, starts: &[(u32, usize)]) -> Option<Stop> {
    let (first, far) = *starts.first()?;
    let shown = &starts[..starts.len().min(ROWS)];
    let many = starts.len();
    Some(Stop {
        kind: Kind::Start,
        title: "Where it starts",
        text: vec![
            format!(
                "{} like {}: no other file uses {}, tests aside, but {} others.",
                if many == 1 { "1 file looks".to_owned() } else { format!("{} look", count(many, "file")) },
                if many == 1 { "an entry point" } else { "entry points" },
                if many == 1 { "it" } else { "them" },
                if many == 1 { "it uses" } else { "they use" },
            ),
            format!(
                "{} reaches the most: {} of {}, directly or through others.",
                name(&atlas.files[first as usize].path),
                far,
                count(atlas.files.len(), "file"),
            ),
        ],
        rows: shown.iter().map(|(file, far)| row(atlas, *file, format!("reaches {}", count(*far, "file")))).collect(),
        lit: shown.iter().map(|(file, _)| (*file, 0.0)).collect(),
        lines: shown.iter().flat_map(|(from, _)| net.uses[*from as usize].iter().map(|to| (*from, *to))).collect(),
    })
}

fn layers(atlas: &Atlas, net: &Net, depth: &[u32]) -> Option<Stop> {
    const FOLDERS: usize = 8;
    let deepest = net.own().map(|file| depth[file as usize]).max().filter(|deepest| *deepest > 0)?;
    let all = folders(atlas, net.own());
    if all.len() < 2 {
        return None;
    }
    let left_out = all.len().saturating_sub(FOLDERS);
    let mean =
        |files: &[u32]| files.iter().map(|file| depth[*file as usize] as f32).sum::<f32>() / files.len().max(1) as f32;
    let mut all: Vec<_> = all.into_iter().take(FOLDERS).map(|(name, files)| (mean(&files), name, files)).collect();
    all.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
    let (top, bottom) = (all.first()?.1, all.last()?.1);
    let mut text = vec![
        format!(
            "A file that uses nothing sits on layer 0, and every file sits one above the highest it uses. The top layer here is {deepest}."
        ),
        format!("{top} sits highest on average, and {bottom} lies at the bottom."),
    ];
    if left_out > 0 {
        text.push(format!("The list shows the {FOLDERS} largest folders."));
    }
    Some(Stop {
        kind: Kind::Layers,
        title: "The layers",
        text,
        rows: all
            .into_iter()
            .map(|(mean, name, files)| Row {
                name: name.to_owned(),
                note: format!("layer {mean:.1} on average"),
                files,
            })
            .collect(),
        lit: net.own().map(|file| (file, 1.0 - depth[file as usize] as f32 / deepest as f32)).collect(),
        lines: Vec::new(),
    })
}

fn leaned(atlas: &Atlas, net: &Net) -> Option<Stop> {
    let path = |file: u32| &atlas.files[file as usize].path;
    let leaning = |file: u32| reach(&net.used, file).len();
    let mut all: Vec<(u32, usize)> = net.own().map(|file| (file, leaning(file))).collect();
    all.sort_by_key(|(file, many)| {
        (std::cmp::Reverse(*many), std::cmp::Reverse(net.used[*file as usize].len()), path(*file))
    });
    let (file, many) = *all.first().filter(|(_, many)| *many > 1)?;
    let users = &net.used[file as usize];
    let steps = reach(&net.used, file);
    let farthest = steps.last().map_or(1, |(_, steps)| *steps);
    let share = many * 100 / (atlas.files.len() - 1).max(1);
    Some(Stop {
        kind: Kind::Leaned,
        title: "The file everything leans on",
        text: vec![
            format!(
                "{} {} {} directly. Counting the files that use those in turn, {} on it, which is {share} percent of the project.",
                count(users.len(), "file"),
                if users.len() == 1 { "uses" } else { "use" },
                name(path(file)),
                lean(many),
            ),
            "A change here can be felt almost anywhere above it.".to_owned(),
        ],
        rows: all
            .iter()
            .take(4)
            .filter(|(_, many)| *many > 0)
            .map(|(file, many)| row(atlas, *file, format!("{} on it", lean(*many))))
            .collect(),
        lit: std::iter::once((file, 0.0))
            .chain(steps.iter().map(|(file, step)| (*file, 0.35 + 0.65 * *step as f32 / farthest as f32)))
            .collect(),
        lines: users.iter().map(|user| (*user, file)).collect(),
    })
}

fn knots(atlas: &Atlas, net: &Net, groups: Vec<Vec<u32>>) -> Option<Stop> {
    // A long loop says more than the two files that use each other inside it, but past this it is noise.
    const LONGEST: usize = 7;
    let mut knots: Vec<Vec<u32>> = groups.into_iter().filter(|group| group.len() > 1).collect();
    knots.sort_by(|a, b| b.len().cmp(&a.len()).then(a.cmp(b)));
    let largest = knots.first()?;
    let members: HashSet<u32> = largest.iter().copied().collect();
    let loops = largest.iter().take(200).filter_map(|file| loop_through(&net.uses, &members, *file));
    let path = loops.min_by_key(|path| {
        let steps = path.len() - 1;
        (steps > LONGEST, if steps > LONGEST { steps } else { LONGEST - steps })
    })?;
    let names: Vec<&str> = path.iter().map(|file| name(&atlas.files[*file as usize].path)).collect();
    let steps = path.len() - 1;
    Some(Stop {
        kind: Kind::Knots,
        title: "Knots",
        text: vec![
            format!(
                "{} of files use each other in a circle, so none of them can be understood or moved alone.",
                count(knots.len(), "group")
            )
            .replace("1 group of files use", "1 group of files uses"),
            format!(
                "The largest ties {} together. One loop in it: {}.",
                count(largest.len(), "file"),
                names.join(" to ")
            ),
        ],
        rows: path[..steps]
            .iter()
            .zip(&path[1..])
            .take(LONGEST)
            .map(|(from, to)| row(atlas, *from, format!("uses {}", name(&atlas.files[*to as usize].path))))
            .collect(),
        lit: largest.iter().map(|file| (*file, if path.contains(file) { 0.0 } else { 0.6 })).collect(),
        lines: path.windows(2).map(|pair| (pair[0], pair[1])).collect(),
    })
}

fn unused(atlas: &Atlas, net: &Net, starts: &[(u32, usize)]) -> Option<Stop> {
    let started: HashSet<u32> = starts.iter().map(|(file, _)| *file).collect();
    let mut files: Vec<u32> = net
        .own()
        .filter(|file| net.used[*file as usize].is_empty() && !started.contains(file))
        // Without symbols it is data or text, and the graph cannot know who reads it.
        .filter(|file| {
            let file = &atlas.files[*file as usize];
            !file.symbols.is_empty() && !starts_by_name(&file.path)
        })
        .collect();
    let bytes = |file: &u32| atlas.files[*file as usize].bytes;
    files.sort_by(|a, b| bytes(b).total_cmp(&bytes(a)).then(a.cmp(b)));
    let many = files.len();
    (many > 0).then(|| Stop {
        kind: Kind::Unused,
        title: "Files nothing uses",
        text: vec![
            format!(
                "No file in the graph uses {}, and {} not look like an entry point.",
                if many == 1 { "this one".to_owned() } else { format!("these {many}") },
                if many == 1 { "it does" } else { "they do" },
            ),
            "They may still be loaded by name, by a framework or from outside, so check before you remove one."
                .to_owned(),
        ],
        rows: files.iter().take(ROWS).map(|file| row(atlas, *file, size(bytes(file)))).collect(),
        lit: files.iter().map(|file| (*file, 0.0)).collect(),
        lines: Vec::new(),
    })
}

fn size(bytes: f64) -> String {
    if bytes < 1000.0 { format!("{bytes:.0} bytes") } else { format!("{:.1} kB", bytes / 1000.0) }
}

fn risk(atlas: &Atlas, net: &Net, churn: &[Option<Churn>]) -> Option<Stop> {
    let tests = net.test.iter().any(|test| *test);
    let known = churn.iter().flatten().any(|churn| churn.lines > 0);
    let change = |file: u32| churn.get(file as usize).copied().flatten().unwrap_or_default();
    let weight = |file: u32| if known { f64::from(change(file).lines) } else { atlas.files[file as usize].bytes };
    let mut all: Vec<(u32, usize, f64)> = net
        .own()
        .filter(|file| !net.used[*file as usize].iter().any(|user| net.test[*user as usize]))
        .map(|file| {
            let many = reach(&net.used, file).len();
            (file, many, many as f64 * weight(file))
        })
        .filter(|(.., score)| *score > 0.0)
        .collect();
    all.sort_by(|a, b| b.2.total_cmp(&a.2).then(a.0.cmp(&b.0)));
    let (file, many, _) = *all.first()?;
    let note = |file: u32| {
        if known { count(change(file).commits as usize, "commit") } else { size(atlas.files[file as usize].bytes) }
    };
    let moves = if known {
        format!(
            "it changed in {}, {} in all",
            count(change(file).commits as usize, "commit"),
            count(change(file).lines as usize, "line")
        )
    } else {
        format!("it is {} long", size(atlas.files[file as usize].bytes))
    };
    Some(Stop {
        kind: Kind::Risk,
        title: "The riskiest file",
        text: vec![
            format!(
                "{} on {}, {moves}, and {}.",
                lean(many),
                name(&atlas.files[file as usize].path),
                if tests { "no test uses it directly" } else { "the graph has no tests at all" },
            ),
            if known {
                "The score is the number of files that lean on it times the lines changed so far.".to_owned()
            } else {
                "There is no git history to read, so the score is the number of files that lean on it times its size."
                    .to_owned()
            },
        ],
        rows: all
            .iter()
            .take(4)
            .map(|(file, many, _)| row(atlas, *file, format!("{} on it, {}", lean(*many), note(*file))))
            .collect(),
        lit: std::iter::once((file, 0.0)).chain(net.used[file as usize].iter().map(|user| (*user, 0.6))).collect(),
        lines: net.used[file as usize].iter().map(|user| (*user, file)).collect(),
    })
}

fn reading(atlas: &Atlas, net: &Net, starts: &[(u32, usize)], depth: &[u32]) -> Option<Stop> {
    let around = |file: u32| {
        let ix = file as usize;
        std::iter::once(file).chain(net.uses[ix].iter().copied()).chain(net.used[ix].iter().copied())
    };
    let program = starts.iter().find(|(file, _)| !is_script(&atlas.files[*file as usize].path)).or(starts.first());
    let mut seen = HashSet::new();
    let mut list: Vec<(u32, usize)> = Vec::new();
    while list.len() < READING {
        let fresh = |file: u32| around(file).filter(|near| !net.test[*near as usize] && !seen.contains(near)).count();
        // The first stop is an entry point, so the list begins where the program does.
        let next = match (list.is_empty(), program) {
            (true, Some((first, _))) => Some((*first, fresh(*first))),
            // A file that uses nothing says little about the rest.
            _ => net
                .own()
                .filter(|file| !net.uses[*file as usize].is_empty())
                .map(|file| (file, fresh(file)))
                .max_by_key(|(file, new)| (*new, std::cmp::Reverse(*file))),
        };
        let Some((file, new)) = next.filter(|(_, new)| *new > 1) else { break };
        seen.extend(around(file).filter(|near| !net.test[*near as usize]));
        list.push((file, new));
    }
    if list.len() < 2 {
        return None;
    }
    let own = net.own().count();
    list[usize::from(program.is_some())..].sort_by_key(|(file, _)| std::cmp::Reverse(depth[*file as usize]));
    let mut near: Vec<u32> =
        seen.iter().copied().filter(|file| list.iter().all(|(picked, _)| picked != file)).collect();
    near.sort_unstable();
    let picked: Vec<u32> = list.iter().map(|(file, _)| *file).collect();
    Some(Stop {
        kind: Kind::Reading,
        title: "Where to start reading",
        text: vec![
            format!("Read these {} in this order, from the top down.", count(list.len(), "file"),),
            format!(
                "Together with the files one step away from them they cover {} of {}, tests aside.",
                seen.len(),
                count(own, "file"),
            ),
        ],
        rows: list
            .iter()
            .map(|(file, _)| {
                let ix = *file as usize;
                row(atlas, *file, format!("uses {}, used by {}", net.uses[ix].len(), net.used[ix].len()))
            })
            .collect(),
        lit: picked.iter().map(|file| (*file, 0.0)).chain(near.into_iter().map(|file| (file, 0.7))).collect(),
        lines: picked.windows(2).map(|pair| (pair[0], pair[1])).collect(),
    })
}

/// The demo project links its files at random. This keeps the links that go down through the layers of an
/// ordinary web service, gives every test the file it is named after, and adds a few that make it whole.
pub fn demo(atlas: &Atlas) -> Atlas {
    const ADDED: [(&str, &str); 11] = [
        ("src/http/router.ts", "src/http/middleware.ts"),
        ("src/http/router.ts", "src/admin/admin-router.ts"),
        ("src/http/router.ts", "src/bookings/booking-service.ts"),
        ("src/http/router.ts", "src/auth/passkey-routes.ts"),
        ("src/http/router.ts", "src/payments/stripe-webhooks.ts"),
        ("src/http/router.ts", "src/search/search-service.ts"),
        ("src/bookings/booking-service.ts", "src/bookings/hold-expiry.ts"),
        ("src/bookings/hold-expiry.ts", "src/bookings/waitlist.ts"),
        ("src/bookings/waitlist.ts", "src/bookings/booking-service.ts"),
        ("src/mail/mailer.ts", "src/mail/unsubscribe.ts"),
        ("src/mail/unsubscribe.ts", "src/mail/mailer.ts"),
    ];
    const LAYERS: [&[&str]; 6] = [
        &["src/lib"],
        &["src/db"],
        &["src/users", "src/berths", "src/mail", "src/notifications"],
        &["src/auth", "src/payments", "src/search"],
        &["src/bookings", "src/reports"],
        &["src/admin", "src/jobs", "src/http"],
    ];
    let path = |ix: u32| atlas.files[ix as usize].path.as_str();
    let layer = |ix: u32| {
        let own = folder(path(ix));
        LAYERS.iter().position(|layer| layer.contains(&own)).unwrap_or(LAYERS.len())
    };
    let kept = |link: &&Link| {
        if is_test(path(link.from)) || is_test(path(link.to)) {
            return false;
        }
        let (from, to) = (layer(link.from), layer(link.to));
        let inside = folder(path(link.from)) == folder(path(link.to)) && link.weight > 1.0;
        // In the top layer the first file of a folder is the one that uses the others.
        from > to
            || match to {
                2..5 => inside && link.from > link.to,
                5 => inside && link.from < link.to,
                _ => false,
            }
    };
    let mut links: Vec<Link> = atlas.links.iter().filter(kept).copied().collect();
    let mut join = |from: Option<u32>, to: Option<u32>| {
        if let (Some(from), Some(to)) = (from, to)
            && !links.iter().any(|link| (link.from, link.to) == (from, to))
        {
            links.push(Link { from, to, weight: 1.0 });
        }
    };
    for (ix, file) in atlas.files.iter().enumerate().filter(|(_, file)| is_test(&file.path)) {
        let subject = file.path.replacen("test/", "src/", 1).replace(".spec", "");
        join(Some(ix as u32), atlas.find(&subject).or_else(|| atlas.find("src/http/router.ts")));
    }
    ADDED.iter().for_each(|(from, to)| join(atlas.find(from), atlas.find(to)));
    links.sort_by_key(|link| (link.from, link.to));
    Atlas { links, ..atlas.clone() }
}

#[cfg(test)]
mod tests {
    use super::super::atlas::AtlasFile;
    use super::*;

    /// main uses a and b, which use core; x, y and z chase each other; lone stands alone.
    fn small() -> Atlas {
        let paths = [
            "src/main.ts",
            "src/a.ts",
            "src/b.ts",
            "src/lib/core.ts",
            "src/x.ts",
            "src/y.ts",
            "src/z.ts",
            "src/lone.ts",
            "test/a.spec.ts",
        ];
        let links = [(0, 1), (0, 2), (1, 3), (2, 3), (1, 4), (4, 5), (5, 6), (6, 4), (8, 1)];
        Atlas {
            files: paths
                .iter()
                .enumerate()
                .map(|(ix, path)| AtlasFile {
                    path: (*path).into(),
                    bytes: 100.0 * (ix + 1) as f64,
                    symbols: vec![ix as u32],
                    ..Default::default()
                })
                .collect(),
            links: links.map(|(from, to)| Link { from, to, weight: 1.0 }).to_vec(),
            ..Default::default()
        }
    }

    fn stop(tour: &Tour, kind: Kind) -> &Stop {
        tour.stops.iter().find(|stop| stop.kind == kind).expect("a stop")
    }

    fn names(stop: &Stop) -> Vec<&str> {
        stop.rows.iter().map(|row| name(&row.name)).collect()
    }

    #[test]
    fn each_stop_names_the_right_files() {
        let tour = Tour::new(&small(), &[]);
        assert_eq!(tour.stops.len(), 8);
        assert!(
            stop(&tour, Kind::Land).text[0].starts_with("This project has 9 files in 3 folders, joined by 9 links")
        );
        assert_eq!(names(stop(&tour, Kind::Start)), ["main.ts"]);
        assert_eq!(stop(&tour, Kind::Start).rows[0].note, "reaches 6 files");
        assert_eq!(names(stop(&tour, Kind::Unused)), ["lone.ts"]);
        let layers = stop(&tour, Kind::Layers);
        assert_eq!(layers.rows.last().map(|row| row.name.as_str()), Some("src/lib"));
        assert_eq!(stop(&tour, Kind::Reading).rows[0].files, [0]);
    }

    #[test]
    fn a_circle_is_one_layer_and_its_loop_is_real() {
        let atlas = small();
        let net = Net::new(&atlas);
        let groups = components(&net.uses);
        assert_eq!(groups.iter().filter(|group| group.len() > 1).collect::<Vec<_>>(), [&[4, 5, 6]]);
        assert_eq!(depths(&net.uses, &groups), [2, 1, 1, 0, 0, 0, 0, 0, 2]);
        let tour = Tour::new(&atlas, &[]);
        let knots = stop(&tour, Kind::Knots);
        assert!(knots.text[1].contains("x.ts to y.ts to z.ts to x.ts"), "{:?}", knots.text);
        assert!(knots.lines.iter().all(|(from, to)| net.uses[*from as usize].contains(to)));
    }

    #[test]
    fn the_carrier_counts_indirect_users_and_risk_follows_churn() {
        let atlas = small();
        let tour = Tour::new(&atlas, &[]);
        // x, y and z carry each other, so each has main, a, the test and the other two.
        assert_eq!(stop(&tour, Kind::Leaned).rows[0].note, "5 files lean on it");
        assert!(stop(&tour, Kind::Risk).text[1].contains("no git history"));
        let mut churn = vec![None; 9];
        churn[3] = Some(Churn { commits: 12, lines: 900 });
        churn[1] = Some(Churn { commits: 90, lines: 90_000 });
        let tour = Tour::new(&atlas, &churn);
        let risk = stop(&tour, Kind::Risk);
        // a.ts changed far more, but a test uses it.
        assert_eq!(names(risk), ["core.ts"]);
        assert!(risk.text[0].contains("12 commits, 900 lines"), "{:?}", risk.text);
    }

    #[test]
    fn stops_with_nothing_to_say_are_left_out() {
        assert!(Tour::new(&Atlas::default(), &[]).stops.is_empty());
        let one = Atlas { files: vec![small().files[0].clone()], ..Default::default() };
        let kinds: Vec<Kind> = Tour::new(&one, &[]).stops.iter().map(|stop| stop.kind).collect();
        assert_eq!(kinds, [Kind::Land]);
    }

    #[test]
    fn long_chains_do_not_run_out_of_stack() {
        let count = 60_000;
        let uses: Vec<Vec<u32>> = (0..count).map(|ix| if ix + 1 < count { vec![ix + 1] } else { Vec::new() }).collect();
        let groups = components(&uses);
        assert_eq!(depths(&uses, &groups)[0], count - 1);
    }

    #[test]
    fn the_demo_project_has_every_stop() {
        let seed = crate::demo::seed(0.0);
        let raw = Atlas::from_wire(seed.files, seed.nodes, seed.edges);
        let atlas = demo(&raw);
        let tour = Tour::new(&atlas, &[]);
        println!("{}", tour.markdown());
        assert_eq!(tour.stops.len(), 8);
        assert_eq!(tour.markdown().matches("\n## ").count(), 8);
        assert_eq!(tour, Tour::new(&atlas, &[]));
    }
}
