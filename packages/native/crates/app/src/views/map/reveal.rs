//! Flying the code map to one file.

use gpui_kit::Context;

use super::CodeMap;

impl CodeMap {
    /// Selects a file and centres it. None while the map is still loading, false when it has no such file.
    pub fn reveal(&mut self, path: &str, cx: &mut Context<Self>) -> Option<bool> {
        let Some(ix) = self.graph.as_ref()?.index_of(path) else { return Some(false) };
        self.hits = vec![ix];
        self.hit_ix = 0;
        self.fly_to_hit(cx);
        self.hits.clear();
        Some(true)
    }
}
