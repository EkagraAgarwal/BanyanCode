use banyan_scene::math::Rng;
use banyan_scene::timeline::{Bar, LaneInput, MarkInput, MarkKind, Millis, Moment, Playhead, Timeline};
use std::time::Instant;

const ALL: [MarkKind; 14] = [
    MarkKind::Prompt,
    MarkKind::Thinking,
    MarkKind::Writing,
    MarkKind::Read,
    MarkKind::Search,
    MarkKind::Edit,
    MarkKind::Shell,
    MarkKind::Verify,
    MarkKind::Web,
    MarkKind::Agent,
    MarkKind::Permission,
    MarkKind::Compaction,
    MarkKind::Error,
    MarkKind::Finished,
];

fn lane_in(id: &str, parent: Option<u32>, started: Millis, ended: Option<Millis>) -> LaneInput {
    LaneInput { id: id.to_string(), title: id.to_string(), parent, started, ended }
}
fn inp(lane: u32, kind: MarkKind, start: Millis, end: Option<Millis>, key: &str) -> MarkInput {
    MarkInput {
        lane,
        kind,
        start,
        end,
        label: key.to_string(),
        key: key.to_string(),
        lines_added: 0,
        lines_removed: 0,
        failed: false,
    }
}

fn frange(rng: &mut Rng, low: Millis, high: Millis) -> Millis {
    f64::from(rng.range(low as f32, high as f32))
}

fn eff(mark: &banyan_scene::timeline::Mark, tl_end: Millis) -> Millis {
    mark.end.unwrap_or(tl_end).max(mark.start)
}

fn naive_at(tl: &Timeline, t: Millis) -> Moment {
    let mut active = Vec::new();
    let mut added = 0u64;
    let mut removed = 0u64;
    let mut last = None;
    for (i, m) in tl.marks.iter().enumerate() {
        if m.start <= t {
            last = Some(i as u32);
            added += u64::from(m.lines_added);
            removed += u64::from(m.lines_removed);
            let on = match m.end {
                None => true,
                Some(e) if e > m.start => t < e,
                Some(_) => t == m.start,
            };
            if on {
                active.push(i as u32);
            }
        }
    }
    let mut lanes_alive: Vec<u32> = Vec::new();
    for (i, lane) in tl.lanes.iter().enumerate() {
        let on = lane.started <= t
            && match lane.ended {
                None => true,
                Some(e) => t < e || (t == e && e == lane.started),
            };
        if on {
            lanes_alive.push(i as u32);
        }
    }
    for &i in &active {
        let lane = tl.marks[i as usize].lane;
        if !lanes_alive.contains(&lane) {
            lanes_alive.push(lane);
        }
    }
    lanes_alive.sort_unstable();
    lanes_alive.dedup();
    let sat = |v: u64| v.min(u64::from(u32::MAX)) as u32;
    Moment { active, last, lanes_alive, added: sat(added), removed: sat(removed) }
}
#[test]
fn scale_inverts_monotonic_and_squeezes_overnight_gap() {
    let hour = 3_600_000.0;
    let end = 8.0 * hour + 30_000.0;
    let tl = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(end))],
        vec![
            inp(0, MarkKind::Prompt, 0.0, Some(5_000.0), "a"),
            inp(0, MarkKind::Read, 10_000.0, Some(15_000.0), "b"),
            inp(0, MarkKind::Read, 10_000.0, Some(12_000.0), "b2"),
            inp(0, MarkKind::Edit, 8.0 * hour, Some(8.0 * hour + 5_000.0), "c"),
            inp(0, MarkKind::Finished, end - 5_000.0, Some(end), "d"),
        ],
        end,
    );
    let gaps = tl.scale.gaps();
    assert_eq!(gaps.len(), 1, "expected one squeezed gap: {gaps:?}");
    let gap = gaps[0];
    assert!(gap.to - gap.from >= 7.0 * hour);
    assert!(gap.x1 > gap.x0 && gap.x1 - gap.x0 <= 0.05, "gap x width {}", gap.x1 - gap.x0);
    assert!((tl.scale.to_x(8.0 * hour) - tl.scale.to_x(15_000.0)) < 0.08);
    // Marks sharing a start share an x.
    assert_eq!(tl.scale.to_x(10_000.0), tl.scale.to_x(10_000.0));
    let mut rng = Rng::new(7);
    let mut samples: Vec<Millis> = (0..400).map(|_| frange(&mut rng, 0.0, end)).collect();
    samples.push(0.0);
    samples.push(end);
    samples.push(15_000.0);
    samples.push(8.0 * hour);
    samples.sort_by(|a, b| a.total_cmp(b));
    let xs: Vec<f32> = samples.iter().map(|&t| tl.scale.to_x(t)).collect();
    for w in xs.windows(2) {
        assert!(w[0] <= w[1], "not monotonic: {} > {}", w[0], w[1]);
    }
    for (&t, &x) in samples.iter().zip(&xs) {
        let back = tl.scale.to_time(x);
        assert!((back - t).abs() <= 250.0, "round trip {t} -> {x} -> {back}");
    }
    assert_eq!(tl.scale.to_x(0.0), 0.0);
    assert_eq!(tl.scale.to_x(end), 1.0);
    assert_eq!(tl.scale.to_time(0.0), 0.0);
    assert_eq!(tl.scale.to_time(1.0), end);
}
#[test]
fn lanes_parent_first_children_by_start_and_rows_never_overlap() {
    let lanes = vec![
        lane_in("grandchild", Some(2), 250_000.0, Some(260_000.0)),
        lane_in("root-a", None, 0.0, Some(300_000.0)),
        lane_in("child-a1", Some(1), 200_000.0, Some(290_000.0)),
        lane_in("child-a2", Some(1), 100_000.0, Some(190_000.0)),
        lane_in("root-b", None, 50_000.0, Some(60_000.0)),
    ];
    // Output lane order: root-a(0), child-a2(1), child-a1(2), grandchild(3), root-b(4).
    let marks = vec![
        inp(1, MarkKind::Thinking, 0.0, Some(10_000.0), "m0"),
        inp(1, MarkKind::Read, 5_000.0, Some(15_000.0), "m1"),
        inp(1, MarkKind::Edit, 12_000.0, Some(20_000.0), "m2"),
        inp(1, MarkKind::Shell, 20_000.0, Some(30_000.0), "m3"),
        inp(3, MarkKind::Read, 100_000.0, Some(101_000.0), "s0"),
        inp(3, MarkKind::Read, 102_000.0, Some(103_000.0), "s1"),
    ];
    let tl = Timeline::build(lanes, marks, 300_000.0);
    let ids: Vec<&str> = tl.lanes.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["root-a", "child-a2", "child-a1", "grandchild", "root-b"]);
    let depths: Vec<u32> = tl.lanes.iter().map(|l| l.depth).collect();
    assert_eq!(depths, [0, 1, 1, 2, 0]);
    assert_eq!(tl.lanes[1].parent, Some(0));
    assert_eq!(tl.lanes[2].parent, Some(0));
    assert_eq!(tl.lanes[3].parent, Some(2));
    assert_eq!(tl.lanes[4].parent, None);
    for (i, lane) in tl.lanes.iter().enumerate() {
        assert_eq!(lane.order, i as u32);
        if let Some(p) = lane.parent {
            assert!((p as usize) < i, "parent must come first");
        }
    }
    // No two positive-duration marks in one lane share a row while overlapping.
    for (i, a) in tl.marks.iter().enumerate() {
        for b in &tl.marks[i + 1..] {
            if a.lane == b.lane && a.row == b.row {
                let overlap = a.start < eff(b, tl.end) && b.start < eff(a, tl.end);
                assert!(!overlap, "marks share row while overlapping: {a:?} {b:?}");
            }
        }
    }
    assert_eq!(tl.lanes[0].rows, 2);
    let seq_rows: Vec<u32> = tl
        .marks
        .iter()
        .filter(|m| m.lane == tl.lanes.iter().position(|l| l.id == "child-a2").unwrap() as u32)
        .map(|m| m.row)
        .collect();
    assert_eq!(seq_rows, [0, 0]);
}
#[test]
fn at_agrees_with_naive_scan_on_seeded_random_timelines() {
    for seed in 0..2_000u64 {
        let mut rng = Rng::new(seed ^ 0x9e37_79b9_7f4a_7c15);
        let n_lanes = 1 + (rng.unit() * 4.0) as usize;
        let mut lanes = Vec::new();
        for i in 0..n_lanes {
            let started = frange(&mut rng, 0.0, 50_000.0);
            let ended = if rng.unit() < 0.3 { None } else { Some(started + frange(&mut rng, 0.0, 200_000.0)) };
            let parent = if i > 0 && rng.unit() < 0.5 { Some((rng.unit() * i as f32) as u32) } else { None };
            lanes.push(lane_in(&format!("lane-{i}"), parent, started, ended));
        }
        let n_marks = (rng.unit() * 30.0) as usize;
        let mut marks = Vec::new();
        for i in 0..n_marks {
            let start = frange(&mut rng, 0.0, 200_000.0);
            let end = if rng.unit() < 0.15 { None } else { Some(start + frange(&mut rng, 0.0, 50_000.0)) };
            let mut m = inp(
                (rng.unit() * n_lanes as f32) as u32,
                ALL[(rng.unit() * ALL.len() as f32) as usize % ALL.len()],
                start,
                end,
                &format!("k{i}"),
            );
            m.lines_added = (rng.unit() * 100.0) as u32;
            m.lines_removed = (rng.unit() * 50.0) as u32;
            m.failed = rng.unit() < 0.2;
            marks.push(m);
        }
        let tl = Timeline::build(lanes, marks, 250_000.0);
        for _ in 0..6 {
            let t = if rng.unit() < 0.5 && !tl.marks.is_empty() {
                let m = &tl.marks[(rng.unit() * tl.marks.len() as f32) as usize % tl.marks.len()];
                if rng.unit() < 0.5 { m.start } else { eff(m, tl.end) }
            } else {
                frange(&mut rng, -10_000.0, 260_000.0)
            };
            assert_eq!(tl.at(t), naive_at(&tl, t), "seed {seed} t {t}");
        }
        assert_eq!(tl.at(f64::NAN), naive_at(&tl, f64::NAN), "seed {seed} NaN");
    }
}
#[test]
fn extend_finish_tick_match_build_from_scratch() {
    let lanes = || vec![lane_in("root", None, 0.0, None), lane_in("child", Some(0), 5_000.0, Some(35_000.0))];
    let initial =
        vec![inp(0, MarkKind::Prompt, 0.0, Some(2_000.0), "p0"), inp(1, MarkKind::Read, 6_000.0, Some(9_000.0), "r0")];
    let mut tl = Timeline::build(lanes(), initial, 10_000.0);
    tl.extend(inp(0, MarkKind::Thinking, 15_000.0, None, "run-a"), 20_000.0);
    // Out-of-order insert overlapping r0 in the child lane.
    tl.extend(inp(1, MarkKind::Search, 7_000.0, Some(8_000.0), "mid"), 20_000.0);
    tl.extend(inp(0, MarkKind::Shell, 30_000.0, None, "run-b"), 35_000.0);
    tl.finish("run-a", 28_000.0, true);
    assert_eq!(tl.end, 35_000.0, "still-running shell holds the edge");
    tl.tick(60_000.0);
    let rebuilt = Timeline::build(
        lanes(),
        vec![
            inp(0, MarkKind::Prompt, 0.0, Some(2_000.0), "p0"),
            inp(1, MarkKind::Read, 6_000.0, Some(9_000.0), "r0"),
            inp(1, MarkKind::Search, 7_000.0, Some(8_000.0), "mid"),
            {
                let mut m = inp(0, MarkKind::Thinking, 15_000.0, Some(28_000.0), "run-a");
                m.failed = true;
                m
            },
            inp(0, MarkKind::Shell, 30_000.0, None, "run-b"),
        ],
        60_000.0,
    );
    assert_eq!(tl.lanes, rebuilt.lanes);
    assert_eq!(tl.marks, rebuilt.marks);
    assert_eq!((tl.start, tl.end), (rebuilt.start, rebuilt.end));
    assert_eq!(tl.scale.gaps(), rebuilt.scale.gaps());
    for t in [0.0, 7_500.0, 16_000.0, 40_000.0, 59_999.0] {
        assert_eq!(tl.scale.to_x(t), rebuilt.scale.to_x(t), "t {t}");
        assert_eq!(tl.at(t), rebuilt.at(t), "t {t}");
    }
    // Tick with nothing running is a no-op.
    let mut done = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(10_000.0))],
        vec![inp(0, MarkKind::Read, 1_000.0, Some(2_000.0), "x")],
        10_000.0,
    );
    let before = done.clone();
    done.tick(999_000.0);
    assert_eq!(done, before);
}
#[test]
fn next_previous_hit_and_snap() {
    let tl = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(40_000.0))],
        vec![
            inp(0, MarkKind::Prompt, 10_000.0, Some(11_000.0), "p"),
            inp(0, MarkKind::Read, 12_000.0, Some(13_000.0), "r"),
            inp(0, MarkKind::Edit, 20_000.0, Some(25_000.0), "e"),
            inp(0, MarkKind::Search, 22_000.0, Some(23_000.0), "s"),
            inp(0, MarkKind::Error, 30_000.0, Some(31_000.0), "err"),
            inp(0, MarkKind::Thinking, 32_000.0, Some(37_000.0), "t"),
        ],
        40_000.0,
    );
    let idx_of = |key: &str| tl.marks.iter().position(|m| m.key == key).unwrap() as u32;
    assert_eq!(tl.next(0.0, &[]), Some(idx_of("p")));
    assert_eq!(tl.next(10_000.0, &[]), Some(idx_of("r")), "strictly after");
    assert_eq!(tl.next(0.0, &[MarkKind::Error]), Some(idx_of("err")));
    assert_eq!(tl.next(39_000.0, &[]), None);
    assert_eq!(tl.previous(40_000.0, &[]), Some(idx_of("t")));
    assert_eq!(tl.previous(32_000.0, &[]), Some(idx_of("err")), "strictly before");
    assert_eq!(tl.previous(40_000.0, &[MarkKind::Prompt]), Some(idx_of("p")));
    assert_eq!(tl.previous(0.0, &[]), None);
    assert_eq!(tl.next(f64::NAN, &[]), None);
    // hit: nearest mark in the lane within reach.
    assert_eq!(tl.hit(tl.scale.to_x(12_500.0), 0, 0.001), Some(idx_of("r")));
    assert_eq!(tl.hit(tl.scale.to_x(16_500.0), 0, 0.01), None);
    assert_eq!(tl.hit(0.5, 9, 1.0), None, "unknown lane");
    // snap: Prompt beats a nearer Read; Edit beats a nearer Search.
    // Nearest boundary of the preferred kind wins (the Prompt end here).
    assert_eq!(tl.snap(tl.scale.to_x(11_500.0), 0.04), 11_000.0);
    assert_eq!(tl.snap(tl.scale.to_x(21_500.0), 0.04), 20_000.0);
    assert_eq!(tl.snap(tl.scale.to_x(31_500.0), 0.04), 31_000.0);
    assert_eq!(tl.snap(tl.scale.to_x(12_000.0), 0.001), 12_000.0);
    // End boundary of the long Thinking mark.
    assert_eq!(tl.snap(tl.scale.to_x(36_800.0), 0.01), 37_000.0);
    let unsnapped = tl.snap(tl.scale.to_x(16_500.0), 0.001);
    assert!((unsnapped - 16_500.0).abs() <= 2.0, "unsnapped {unsnapped}");
}
#[test]
fn visible_merges_close_neighbours_and_stays_within_pixels_per_row() {
    // Dense Read marks: 5 ms long every 10 ms for 2 s, one failing.
    let mut marks = Vec::new();
    for i in 0..200 {
        let start = f64::from(i) * 10.0;
        let mut m = inp(0, MarkKind::Read, start, Some(start + 5.0), &format!("r{i}"));
        m.failed = i == 100;
        marks.push(m);
    }
    // Sparse Edit marks in a second lane over 100 s.
    for i in 0..100 {
        let start = f64::from(i) * 1_000.0;
        marks.push(inp(1, MarkKind::Edit, start, Some(start + 200.0), &format!("e{i}")));
    }
    let tl = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(100_000.0)), lane_in("child", Some(0), 0.0, Some(100_000.0))],
        marks,
        100_000.0,
    );
    let bars = tl.visible(0.0, 1.0, 500.0);
    let merged = bars.iter().find(|b| b.count > 100).expect("dense reads merge");
    assert_eq!(merged.kind, MarkKind::Read);
    assert!(merged.failed, "a failed constituent marks the bar");
    assert_eq!(tl.marks[merged.mark as usize].key, "r0");
    // Narrow window: clipped, and never more bars than pixels allow per row.
    let (x0, x1, width) = (0.1f32, 0.2f32, 1_000.0f32);
    let window = tl.visible(x0, x1, width);
    assert!(!window.is_empty());
    for b in &window {
        assert!(b.x0 >= x0 && b.x1 <= x1 && b.x0 <= b.x1, "unclipped {b:?}");
    }
    let mut per_row: std::collections::HashMap<(u32, u32), usize> = std::collections::HashMap::new();
    for b in &window {
        *per_row.entry((b.lane, b.row)).or_default() += 1;
    }
    for (_, n) in per_row {
        assert!(n <= (width / 2.0) as usize + 1, "too many bars in a row: {n}");
    }
    // Counted marks match a naive overlap count (positive durations).
    let (t0, t1) = (tl.scale.to_time(x0), tl.scale.to_time(x1));
    let naive = tl.marks.iter().filter(|m| m.start < t1 && eff(m, tl.end) > t0).count();
    let counted: u32 = window.iter().map(|b| b.count).sum();
    assert_eq!(counted as usize, naive);
    assert!(tl.visible(0.5, 0.5, 800.0).is_empty());
    assert_eq!(tl.visible(1.0, 0.0, 800.0), tl.visible(0.0, 1.0, 800.0));
}
#[test]
fn a_mark_at_the_very_end_is_drawn() {
    let tl = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(10_000.0))],
        vec![
            inp(0, MarkKind::Prompt, 0.0, Some(4_000.0), "p"),
            inp(0, MarkKind::Finished, 10_000.0, Some(10_000.0), "done"),
        ],
        10_000.0,
    );
    let last = |x0: f32, x1: f32| tl.visible(x0, x1, 500.0).last().map(|bar| (bar.kind, bar.x0));
    assert_eq!(last(0.0, 1.0), Some((MarkKind::Finished, 1.0)));
    assert_eq!(last(0.9, 1.0), Some((MarkKind::Finished, 1.0)));
    assert_eq!(last(0.0, 0.9), Some((MarkKind::Prompt, 0.0)));
}

#[test]
fn ticks_never_overlap_and_labels_from_start() {
    // 45 s session at 450 px: 10 s steps land 100 px apart.
    let tl45 = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(45_000.0))],
        vec![inp(0, MarkKind::Prompt, 0.0, Some(45_000.0), "all")],
        45_000.0,
    );
    let ticks = tl45.ticks(0.0, 1.0, 450.0);
    let labels: Vec<&str> = ticks.iter().map(|t| t.label.as_str()).collect();
    assert_eq!(labels, ["0:00", "0:10", "0:20", "0:30", "0:40"]);
    // 2 h 05 m session, one long mark: hour labels appear.
    let total = 7_500_000.0;
    let tl_long = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(total))],
        vec![inp(0, MarkKind::Thinking, 0.0, Some(total), "all")],
        total,
    );
    let ticks = tl_long.ticks(0.0, 1.0, 1_250.0);
    assert!(ticks.iter().any(|t| t.label == "1h 00m"), "{ticks:?}");
    assert!(ticks.iter().any(|t| t.label.contains('h')));
    for view in [(0.0f32, 1.0f32, 800.0f32), (0.25, 0.75, 500.0), (0.9, 1.0, 300.0)] {
        let ts = tl_long.ticks(view.0, view.1, view.2);
        for t in &ts {
            assert!(t.x >= view.0 && t.x <= view.1, "tick outside view {t:?}");
        }
        for w in ts.windows(2) {
            let px = (w[1].x - w[0].x) * view.2;
            assert!(px >= 70.0 - 1e-3, "ticks {px}px apart: {w:?}");
        }
    }
    assert!(tl_long.ticks(0.0, 1.0, 0.0).is_empty());
    assert!(tl_long.ticks(0.0, 1.0, f32::NAN).is_empty());
}

#[test]
fn density_channels_are_bounded_and_attributed() {
    let tl = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(100_000.0)), lane_in("child", Some(0), 0.0, Some(100_000.0))],
        vec![
            inp(0, MarkKind::Edit, 0.0, Some(10_000.0), "e"),
            inp(1, MarkKind::Edit, 0.0, Some(10_000.0), "e2"),
            inp(0, MarkKind::Read, 10_000.0, Some(20_000.0), "r"),
            inp(0, MarkKind::Shell, 20_000.0, Some(30_000.0), "sh"),
            inp(0, MarkKind::Thinking, 30_000.0, Some(40_000.0), "th"),
            inp(0, MarkKind::Edit, 50_000.0, Some(50_000.0), "point"),
            inp(0, MarkKind::Finished, 40_000.0, Some(100_000.0), "fill"),
        ],
        100_000.0,
    );
    let d = tl.density(10);
    assert_eq!(d.len(), 10);
    for bucket in &d {
        for v in bucket {
            assert!((0.0..=1.0).contains(v), "density out of range {v}");
        }
    }
    let full = |v: f32| (v - 1.0).abs() < 1e-5;
    assert!(full(d[0][0]), "two overlapping edits clamp to full: {:?}", d[0]);
    assert_eq!(d[1][0], 0.0);
    assert!(full(d[1][1]), "read is a tool: {:?}", d[1]);
    assert!(full(d[2][1]), "shell is a tool: {:?}", d[2]);
    assert!(full(d[3][2]), "thinking is text: {:?}", d[3]);
    assert!(d[5][0] > 0.0, "zero-duration edit still registers");
    assert!(tl.density(0).is_empty());
    assert_eq!(tl.density(3).len(), 3);
}
#[test]
fn playback_crosses_gaps_quickly_and_ends_live() {
    let hour = 3_600_000.0;
    let end = 8.0 * hour + 5_000.0;
    let tl = Timeline::build(
        vec![lane_in("root", None, 0.0, Some(end))],
        vec![inp(0, MarkKind::Prompt, 0.0, Some(5_000.0), "a"), inp(0, MarkKind::Edit, 8.0 * hour, Some(end), "b")],
        end,
    );
    assert_eq!(tl.scale.gaps().len(), 1);
    let gap = tl.scale.gaps()[0];
    // Gap crossing from its start takes at most 0.4 s of real time.
    for (speed, limit) in [(1.0f32, 0.4f32), (2.0, 0.4), (0.5, 0.4)] {
        let mut ph = Playhead::live();
        assert!(ph.is_live());
        assert_eq!(ph.position(), None);
        ph.seek(gap.from);
        assert!(!ph.is_live());
        ph.play(speed);
        let mut elapsed = 0.0f32;
        while ph.position().is_some_and(|p| p < gap.to) && elapsed < 5.0 {
            assert!(ph.step(0.016, &tl) || ph.is_live());
            elapsed += 0.016;
        }
        assert!(ph.position().is_none_or(|p| p >= gap.to), "never crossed gap");
        assert!(elapsed <= limit + 0.016, "speed {speed} crossed in {elapsed}s");
    }
    // From the start it reaches the end and goes live.
    let mut ph = Playhead::live();
    ph.seek(0.0);
    ph.play(20.0);
    let mut steps = 0;
    while ph.step(0.05, &tl) {
        steps += 1;
        assert!(steps < 10_000);
    }
    assert!(ph.is_live());
    assert_eq!(ph.position(), None);
    assert!(!ph.step(0.05, &tl), "live head does not move");
    // Paused head stays put; bad speeds and dt are sanitised.
    ph.seek(1_000.0);
    ph.pause();
    assert!(!ph.is_playing());
    assert!(!ph.step(1.0, &tl));
    assert_eq!(ph.position(), Some(1_000.0));
    ph.play(f32::NAN);
    assert_eq!(ph.speed(), 1.0);
    assert!(!ph.step(-1.0, &tl));
    assert!(!ph.step(f32::NAN, &tl));
    assert_eq!(ph.position(), Some(1_000.0));
    ph.seek(f64::NAN);
    assert_eq!(ph.position(), Some(0.0));
    ph.go_live();
    assert!(ph.is_live() && ph.is_playing());
}
#[test]
fn degenerate_inputs_do_not_panic() {
    // Empty timeline.
    let empty = Timeline::build(vec![], vec![], 1234.0);
    assert_eq!((empty.start, empty.end), (1234.0, 1234.0));
    assert!(empty.lanes.is_empty() && empty.marks.is_empty());
    assert_eq!(empty.scale.to_x(1234.0), 0.0);
    assert_eq!(empty.scale.to_time(0.5), 1234.0);
    assert!(empty.scale.gaps().is_empty());
    let m = empty.at(1234.0);
    assert!(m.active.is_empty() && m.last.is_none() && m.lanes_alive.is_empty());
    assert_eq!(empty.next(0.0, &[]), None);
    assert_eq!(empty.previous(9_999.0, &[]), None);
    assert_eq!(empty.hit(0.5, 0, 0.1), None);
    assert_eq!(empty.snap(0.5, 0.1), 1234.0);
    assert!(empty.visible(0.0, 1.0, 800.0).is_empty());
    assert!(empty.density(4).iter().all(|b| *b == [0.0, 0.0, 0.0]));
    let _ = empty.ticks(0.0, 1.0, 800.0);
    // One zero-duration mark.
    let one = Timeline::build(
        vec![lane_in("root", None, 5_000.0, Some(5_000.0))],
        vec![{
            let mut m = inp(0, MarkKind::Edit, 5_000.0, Some(5_000.0), "only");
            m.lines_added = 3;
            m
        }],
        5_000.0,
    );
    assert_eq!(one.start, one.end);
    let at = one.at(5_000.0);
    assert_eq!(at.active, [0]);
    assert_eq!(at.added, 3);
    assert!(one.at(4_999.0).active.is_empty());
    // End before start is clamped, lanes included.
    let backwards = Timeline::build(
        vec![lane_in("root", None, 10_000.0, Some(5_000.0))],
        vec![inp(0, MarkKind::Read, 10_000.0, Some(2_000.0), "bad")],
        10_000.0,
    );
    assert!(backwards.end >= backwards.start);
    assert_eq!(backwards.marks[0].end, Some(10_000.0));
    assert_eq!(backwards.lanes[0].ended, Some(10_000.0));
    // NaN and infinities everywhere, plus identical times.
    let weird = Timeline::build(
        vec![lane_in("root", None, f64::NAN, Some(f64::NAN)), lane_in("same", Some(0), 1_000.0, Some(1_000.0))],
        vec![
            inp(0, MarkKind::Prompt, f64::NAN, Some(f64::NAN), "nan"),
            inp(1, MarkKind::Edit, 1_000.0, Some(1_000.0), "same1"),
            inp(1, MarkKind::Edit, 1_000.0, Some(1_000.0), "same2"),
            inp(99, MarkKind::Read, f64::INFINITY, None, "far-lane"),
        ],
        f64::NAN,
    );
    assert!(weird.start.is_finite() && weird.end.is_finite());
    assert!(weird.end >= weird.start);
    for t in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY, 0.0, 1_000.0] {
        let _ = weird.at(t);
        let _ = weird.next(t, &[]);
        let _ = weird.previous(t, &[MarkKind::Edit]);
        let _ = weird.snap(t as f32, f32::NAN);
        let _ = weird.hit(t as f32, 0, f32::NAN);
    }
    let _ = weird.visible(f32::NAN, f32::INFINITY, f32::NAN);
    let _ = weird.ticks(f32::NAN, 1.0, f32::INFINITY);
    let _ = weird.density(4);
    let mut ph = Playhead::live();
    ph.seek(f64::INFINITY);
    let _ = ph.step(f32::INFINITY, &weird);
}
#[test]
fn perf_build_and_visible() {
    let n = 50_000usize;
    let mut marks = Vec::with_capacity(n);
    for i in 0..n {
        let start = i as f64 * 10.0;
        let kind = MarkKind::Read;
        marks.push(inp(0, kind, start, Some(start + 5.0), &format!("m{i}")));
    }
    let end = n as f64 * 10.0;
    let started = Instant::now();
    let tl = Timeline::build(vec![lane_in("root", None, 0.0, Some(end))], marks, end);
    let build_ms = started.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(tl.marks.len(), n);
    assert_eq!(tl.lanes[0].rows, 1, "sequential marks share one row");
    let started = Instant::now();
    let bars = tl.visible(0.25, 0.26, 1_000.0);
    let visible_ms = started.elapsed().as_secs_f64() * 1_000.0;
    assert!(!bars.is_empty());
    let counted: u32 = bars.iter().map(|b| b.count).sum();
    assert!(counted > 0);
    let started = Instant::now();
    let full = tl.visible(0.0, 1.0, 1_000.0);
    let full_ms = started.elapsed().as_secs_f64() * 1_000.0;
    assert!(!full.is_empty());
    eprintln!("build 50k: {build_ms:.2} ms, visible window: {visible_ms:.3} ms, visible full: {full_ms:.3} ms");
    #[cfg(not(debug_assertions))]
    {
        assert!(build_ms < 150.0, "build took {build_ms:.2} ms");
        assert!(visible_ms < 1.0, "visible took {visible_ms:.3} ms");
    }
}

/// Marks close together, pauses, marks without length and a few that still run.
fn busy_session(rng: &mut Rng, count: usize) -> Timeline {
    let mut now = 1.0e12;
    let lanes = (0..6).map(|ix| lane_in(&format!("l{ix}"), (ix > 2).then_some(1), now, None)).collect();
    let marks = (0..count)
        .map(|ix| {
            let pause = if rng.unit() < 0.04 { 90_000.0 } else { 700.0 };
            now += frange(rng, 0.0, pause).floor();
            let end = match rng.next_u64() % 8 {
                0 => Some(now),
                1 if ix + 20 > count => None,
                _ => Some(now + frange(rng, 0.0, 5_000.0)),
            };
            let kind = [MarkKind::Edit, MarkKind::Read, MarkKind::Writing][(rng.next_u64() % 3) as usize];
            let mut mark = inp((rng.next_u64() % 6) as u32, kind, now, end, &format!("k{ix}"));
            mark.failed = rng.unit() < 0.1;
            mark
        })
        .collect();
    Timeline::build(lanes, marks, now + 1_000.0)
}

fn plain_visible(tl: &Timeline, lo: f32, hi: f32, width: f32) -> Vec<Bar> {
    let (from, to) = (tl.scale.to_time(lo), tl.scale.to_time(hi));
    let mut bars: Vec<Bar> = Vec::new();
    for (lane, row) in tl.lanes.iter().zip(0u32..).flat_map(|(lane, ix)| (0..lane.rows).map(move |row| (ix, row))) {
        let first = bars.len();
        for (mark, ix) in tl.marks.iter().zip(0u32..) {
            let shows = mark.start < to && (mark.start >= from || mark.end.is_none_or(|end| end > from));
            if !shows || (mark.lane, mark.row) != (lane, row) {
                continue;
            }
            let (x0, x1) = (tl.scale.to_x(mark.start), tl.scale.to_x(eff(mark, tl.end)));
            match bars[first..].last_mut().filter(|bar| bar.kind == mark.kind && x0 - bar.x1 < 2.0 / width) {
                Some(bar) => {
                    bar.x1 = bar.x1.max(x1);
                    bar.count += 1;
                    bar.failed |= mark.failed;
                }
                None => {
                    bars.push(Bar { lane, row, kind: mark.kind, x0, x1, count: 1, failed: mark.failed, mark: ix });
                }
            }
        }
    }
    bars.iter().map(|bar| Bar { x0: bar.x0.clamp(lo, hi), x1: bar.x1.clamp(lo, hi), ..*bar }).collect()
}

fn plain_density(tl: &Timeline, buckets: usize) -> Vec<[f32; 3]> {
    let edge = |ix: usize| tl.scale.to_time(ix as f32 / buckets as f32);
    let bucket = |at: Millis| ((f64::from(tl.scale.to_x(at)) * buckets as f64).floor() as usize).min(buckets - 1);
    let mut sums = vec![[0.0f64; 3]; buckets];
    for mark in &tl.marks {
        let channel = [MarkKind::Edit, MarkKind::Read].iter().position(|kind| *kind == mark.kind).unwrap_or(2);
        let (from, to) = (mark.start, eff(mark, tl.end));
        for (ix, sum) in sums.iter_mut().enumerate().take(bucket(to) + 1).skip(bucket(from)) {
            let (low, high) = (edge(ix), edge(ix + 1));
            if to > from {
                sum[channel] += (to.min(high) - from.max(low)).max(0.0);
            } else if from >= low && (from < high || (ix + 1 == buckets && from <= high)) {
                sum[channel] += 1_000.0;
            }
        }
    }
    let share = |ix: usize, sum: f64| match edge(ix + 1) - edge(ix) {
        long if long > 0.0 => (sum / long).clamp(0.0, 1.0) as f32,
        _ => f32::from(u8::from(sum > 0.0)),
    };
    sums.iter().enumerate().map(|(ix, sum)| sum.map(|sum| share(ix, sum))).collect()
}

#[test]
fn bars_and_density_match_a_plain_walk_over_every_mark() {
    for seed in 0..15 {
        let mut rng = Rng::new(seed);
        let tl = busy_session(&mut rng, 20 + seed as usize * 40);
        for buckets in [1, 7, 200] {
            assert_eq!(tl.density(buckets), plain_density(&tl, buckets), "seed {seed}, {buckets} buckets");
        }
        assert_eq!(tl.visible(0.0, 1.0, 1400.0), plain_visible(&tl, 0.0, 1.0, 1400.0), "seed {seed}");
        for _ in 0..12 {
            let (a, b, width) = (rng.unit(), rng.unit(), rng.range(50.0, 3_000.0));
            let (lo, hi) = (a.min(b), a.max(b));
            if lo < hi {
                assert_eq!(tl.visible(lo, hi, width), plain_visible(&tl, lo, hi, width), "seed {seed} {lo} to {hi}");
            }
        }
    }
}

#[test]
fn odd_sessions_still_give_a_sound_timeline() {
    const TIMES: [Millis; 10] =
        [0.0, 1_000.0, 1_000.0, 1_000.5, 30_000.0, 9.0e7, -5_000.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY];
    for seed in 0..400 {
        let mut rng = Rng::new(seed);
        let mut pick = |limit: usize| (rng.next_u64() % limit as u64) as usize;
        let lane_count = pick(5);
        let lanes: Vec<LaneInput> = (0..lane_count)
            .map(|ix| {
                let parent = (pick(2) == 0).then(|| pick(7) as u32);
                let ended = (pick(2) == 0).then(|| TIMES[pick(10)]);
                lane_in(&format!("l{ix}"), parent, TIMES[pick(10)], ended)
            })
            .collect();
        let marks: Vec<MarkInput> = (0..pick(25))
            .map(|ix| {
                let lane = [pick(5) as u32, pick(9) as u32, u32::MAX][pick(3)];
                let end = (pick(4) != 0).then(|| TIMES[pick(10)]);
                inp(lane, ALL[pick(14)], TIMES[pick(10)], end, &format!("k{}", ix / 2))
            })
            .collect();
        let now = TIMES[pick(10)];
        let mut tl = Timeline::build(lanes, marks.clone(), now);
        assert_eq!(tl.marks.len(), marks.len());
        for step in 0..4 {
            let sound = |at: f32| (0.0..=1.0).contains(&at);
            assert!(tl.start.is_finite() && tl.end.is_finite() && tl.start <= tl.end);
            assert!(tl.marks.is_sorted_by_key(|mark| mark.start));
            for (ix, mark) in tl.marks.iter().enumerate() {
                assert!(mark.start.is_finite() && mark.end.is_none_or(|end| end >= mark.start && end.is_finite()));
                assert!(mark.row < tl.lanes[mark.lane as usize].rows);
                for other in &tl.marks[ix + 1..] {
                    if (mark.lane, mark.row) == (other.lane, other.row) {
                        assert!(eff(mark, tl.end) <= other.start, "seed {seed} step {step}: marks cover each other");
                    }
                }
            }
            let mut last = (0.0, tl.start);
            for ix in 0..=300 {
                let x = ix as f32 / 300.0;
                let time = tl.scale.to_time(x);
                assert!(time >= last.1, "seed {seed}: time runs backwards at {x}");
                let back = tl.scale.to_x(time);
                assert!(sound(back) && back >= last.0, "seed {seed}: x runs backwards at {x}");
                if tl.end > tl.start {
                    // A stretch of time can be too short for a clock that counts from 1970, never wider than a step.
                    assert!((back - x).abs() < 1e-3, "seed {seed}: {x} came back as {back}");
                }
                last = (back, time);
            }
            for at in TIMES {
                assert!(sound(tl.scale.to_x(at)));
                assert_eq!(format!("{:?}", tl.at(at)), format!("{:?}", naive_at(&tl, at)));
                tl.next(at, &[]);
                tl.previous(at, &[MarkKind::Edit]);
            }
            for x in [0.0, 0.3, 1.0, -4.0, 9.0, f32::NAN, f32::INFINITY] {
                assert!(tl.snap(x, 0.1).is_finite());
                assert!(tl.hit(x, 0, 0.1).is_none_or(|ix| tl.marks[ix as usize].lane == 0));
                for bar in tl.visible(x, 1.0 - x, 800.0) {
                    assert!(sound(bar.x0) && sound(bar.x1) && bar.x0 <= bar.x1 && bar.count > 0);
                }
                let ticks = tl.ticks(x, 1.0 - x, 800.0);
                assert!(ticks.windows(2).all(|pair| (pair[1].x - pair[0].x) * 800.0 >= 69.9));
            }
            assert!(tl.density(37).iter().flatten().all(|share| sound(*share)));
            match step {
                0 => tl.extend(inp(pick(9) as u32, ALL[pick(14)], TIMES[pick(10)], None, "live"), TIMES[pick(10)]),
                1 => tl.finish("live", TIMES[pick(10)], true),
                _ => tl.tick(TIMES[pick(10)]),
            }
        }
    }
}
