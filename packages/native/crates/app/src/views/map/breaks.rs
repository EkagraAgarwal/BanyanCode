//! What can break: the changed files are the seeds, and everything within
//! three steps of them is marked by its distance.

use std::collections::HashSet;

use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::{Sizable, StyledExt, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{Context, SharedString, div};

use super::{CodeMap, blast_counts, file_at};
use crate::theme::Palette;
use crate::words;

impl CodeMap {
    /// Turns break mode on with the session's changed files as seeds, or off.
    pub(super) fn toggle_break(&mut self, cx: &mut Context<Self>) {
        self.break_on = !self.break_on;
        self.break_seeds.clear();
        if self.break_on {
            self.break_seeds = self.edited.clone();
            if let Some(graph) = self.graph.clone() {
                self.break_seeds.extend(self.worktree.iter().filter_map(|path| file_at(&graph, path, "", &self.root)));
            }
        }
        self.recompute_blast();
        cx.notify();
    }

    /// Break mode with one file as the only seed, from the inspector.
    pub(super) fn break_with(&mut self, ix: u32, cx: &mut Context<Self>) {
        self.break_on = true;
        self.break_seeds = HashSet::from([ix]);
        self.recompute_blast();
        if self.crowded() {
            self.select(None, cx);
        }
        cx.notify();
    }

    /// Clicking a block in break mode adds or removes it as a seed. Removing
    /// the last seed turns the mode off.
    pub(super) fn toggle_seed(&mut self, ix: u32, cx: &mut Context<Self>) {
        if !self.break_seeds.remove(&ix) {
            self.break_seeds.insert(ix);
        }
        if self.break_seeds.is_empty() {
            self.break_on = false;
        }
        self.recompute_blast();
        cx.notify();
    }

    /// Rebuilds distances from the seeds the current graph still has. Runs on
    /// every sync while the mode is on, so a seed the moment passes goes quiet.
    pub(super) fn refresh_break(&mut self) {
        let Some(graph) = self.graph.clone() else { return };
        self.break_seeds.retain(|ix| (*ix as usize) < graph.nodes.len());
        if self.break_seeds.is_empty() {
            self.break_on = false;
        }
        self.recompute_blast();
    }

    /// Distances and counts from the seeds, then the step map the scene reads.
    pub(super) fn recompute_blast(&mut self) {
        self.sel_gen += 1;
        self.break_dist.clear();
        self.break_counts = [0; 4];
        if !self.break_on {
            self.break_seeds.clear();
            self.recompute_steps();
            return;
        }
        if let Some(graph) = self.graph.clone() {
            let seeds: Vec<u32> = self.break_seeds.iter().copied().collect();
            (self.break_counts, self.break_dist) = blast_counts(&graph, &seeds, 3, self.mask_now());
        }
        self.recompute_steps();
    }

    /// The banner under the toolbar: what the change puts at risk, the seeds
    /// as removable chips, and an invitation to click more files in.
    pub(super) fn banner(&self, p: Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Some(graph) = self.graph.as_ref() else { return div() };
        let others: usize = self.break_counts[1..].iter().sum();
        let tests = self
            .break_dist
            .iter()
            .filter(|(ix, dist)| **dist > 0 && words::is_test(&graph.nodes[**ix as usize].path))
            .count();
        let seeds = self.break_counts[0];
        let headline = if others == 0 {
            format!("Nothing depends on {}.", if seeds == 1 { "this file" } else { "these files" })
        } else {
            let mut text = format!(
                "Changing {} {} can break {} {}.",
                seeds,
                if seeds == 1 { "file" } else { "files" },
                others,
                if others == 1 { "other" } else { "others" },
            );
            if tests > 0 {
                text.push_str(&format!(" {} {} can catch it.", tests, if tests == 1 { "test" } else { "tests" }));
            }
            text
        };
        let mut seed_ix: Vec<u32> = self.break_seeds.iter().copied().collect();
        seed_ix.sort_by(|a, b| graph.nodes[*a as usize].name.cmp(&graph.nodes[*b as usize].name));
        let chips = seed_ix.into_iter().map(|ix| {
            let name = graph.nodes[ix as usize].name.clone();
            h_flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded(p.corners.normal)
                .border_1()
                .border_color(p.line)
                .bg(p.lifted)
                .child(div().text_xs().font_semibold().child(name.clone()))
                .child(
                    Button::new(SharedString::from(format!("map-seed-x-{ix}")))
                        .ghost()
                        .xsmall()
                        .label("\u{d7}")
                        .tooltip(format!("Remove {name}"))
                        .accessibility_label(format!("Remove {name}"))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_seed(ix, cx))),
                )
                .into_any_element()
        });
        v_flex()
            .gap_1()
            .px_3()
            .py_2()
            .rounded(p.corners.normal)
            .border_1()
            .border_color(p.coral)
            .bg(p.raised)
            .child(div().text_sm().child(headline))
            .child(
                h_flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(chips)
                    .child(div().text_xs().text_color(p.muted).child("Click a file to add it")),
            )
    }
}
