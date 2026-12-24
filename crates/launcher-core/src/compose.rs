//! Merges launcher candidates into the final bounded list. Generic over the payload type so that the
//! UI and the Windows layer can attach whatever they need. Owner: SF-12.
//!
//! Order for typed input:
//! 1. the calculator result, when there is one;
//! 2. exact command and web keyword matches, in the order given;
//! 3. everything else by effective score (`score`, plus `APP_BONUS` for apps; stable for ties).
//!
//! Section 3 is filled in two passes. The first takes at most `per_source` items from each source,
//! so one source can not crowd out the others. The second fills what is left in score order. Items
//! with an already used `key` are dropped. The total never exceeds `max_total`.
//!
//! Blank input: favorites, then recent, then frequent apps, each capped by `per_source` in the first
//! pass and then filled in the same order.

use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    App,
    File,
    Command,
    Web,
    Calc,
    Recent,
    Favorite,
}

const SOURCE_COUNT: usize = 7;

impl Source {
    fn index(self) -> usize {
        self as usize
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct LauncherItem<P> {
    pub source: Source,
    pub title: String,
    pub subtitle: String,
    pub score: i32,
    /// Identity for de-duplication, for example a folded path or a stable id. Items with the same
    /// key are shown once, the first one wins.
    pub key: String,
    pub payload: P,
}

/// Added to the score of apps, so that an app ranks above a file of the same match tier. Smaller
/// than the gap between two tiers in `search_core::matcher`.
pub const APP_BONUS: i32 = 500;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    pub max_total: usize,
    /// First-pass cap per source. 0 means no preference: items fill in order.
    pub per_source: usize,
}

/// Candidates for typed input, already split by the caller.
pub struct Candidates<P> {
    /// The calculator result, at most one.
    pub calc: Option<LauncherItem<P>>,
    /// Command or web items whose keyword was typed exactly.
    pub exact: Vec<LauncherItem<P>>,
    /// Everything else, with the producer's own scores.
    pub others: Vec<LauncherItem<P>>,
}

struct Builder<P> {
    out: Vec<LauncherItem<P>>,
    seen: HashSet<String>,
    counts: [usize; SOURCE_COUNT],
    limits: Limits,
}

impl<P> Builder<P> {
    fn new(limits: Limits) -> Self {
        Builder { out: Vec::new(), seen: HashSet::new(), counts: [0; SOURCE_COUNT], limits }
    }

    fn full(&self) -> bool {
        self.out.len() >= self.limits.max_total
    }

    fn take(&mut self, item: LauncherItem<P>) {
        self.seen.insert(item.key.clone());
        self.counts[item.source.index()] += 1;
        self.out.push(item);
    }

    /// Takes the item without a per-source cap, unless full or a duplicate.
    fn offer(&mut self, item: LauncherItem<P>) {
        if !self.full() && !self.seen.contains(&item.key) {
            self.take(item);
        }
    }

    /// First pass: takes items under the per-source cap and returns the ones that hit it.
    fn fill_capped(&mut self, items: Vec<LauncherItem<P>>) -> Vec<LauncherItem<P>> {
        let mut overflow = Vec::new();
        for item in items {
            if self.full() {
                break;
            }
            if self.seen.contains(&item.key) {
                continue;
            }
            if self.counts[item.source.index()] < self.limits.per_source {
                self.take(item);
            } else {
                overflow.push(item);
            }
        }
        overflow
    }

    /// Second pass: fills the remaining room in the given order, ignoring the cap.
    fn fill_rest(&mut self, items: Vec<LauncherItem<P>>) {
        for item in items {
            self.offer(item);
        }
    }
}

fn effective_score<P>(item: &LauncherItem<P>) -> i32 {
    let bonus = if item.source == Source::App { APP_BONUS } else { 0 };
    item.score.saturating_add(bonus)
}

/// Merges candidates for typed input. Never returns more than `limits.max_total` items.
pub fn compose<P>(candidates: Candidates<P>, limits: Limits) -> Vec<LauncherItem<P>> {
    let mut builder = Builder::new(limits);
    if let Some(calc) = candidates.calc {
        builder.offer(calc);
    }
    for item in candidates.exact {
        builder.offer(item);
    }
    let mut others = candidates.others;
    others.sort_by_key(|item| std::cmp::Reverse(effective_score(item)));
    let overflow = builder.fill_capped(others);
    builder.fill_rest(overflow);
    builder.out
}

/// Merges the blank-input view: favorites, then recent, then frequent apps. Each list keeps its
/// order; the caller sorts them. A key shown as a favorite is not shown again as recent.
pub fn compose_blank<P>(
    favorites: Vec<LauncherItem<P>>,
    recent: Vec<LauncherItem<P>>,
    frequent_apps: Vec<LauncherItem<P>>,
    limits: Limits,
) -> Vec<LauncherItem<P>> {
    let mut builder = Builder::new(limits);
    let overflow: Vec<Vec<LauncherItem<P>>> =
        [favorites, recent, frequent_apps].into_iter().map(|group| builder.fill_capped(group)).collect();
    for group in overflow {
        builder.fill_rest(group);
    }
    builder.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(source: Source, key: &str, score: i32) -> LauncherItem<u32> {
        LauncherItem {
            source,
            title: key.to_string(),
            subtitle: String::new(),
            score,
            key: key.to_string(),
            payload: score as u32,
        }
    }

    fn keys<P>(items: &[LauncherItem<P>]) -> Vec<&str> {
        items.iter().map(|i| i.key.as_str()).collect()
    }

    const BIG: Limits = Limits { max_total: 100, per_source: 100 };

    #[test]
    fn calculator_then_exact_then_scored() {
        let candidates = Candidates {
            calc: Some(item(Source::Calc, "calc", 1)),
            exact: vec![item(Source::Web, "web:g", 0), item(Source::Command, "cmd:lock", 0)],
            others: vec![item(Source::File, "f1", 9000), item(Source::File, "f2", 8000)],
        };
        let out = compose(candidates, BIG);
        assert_eq!(keys(&out), vec!["calc", "web:g", "cmd:lock", "f1", "f2"]);
    }

    #[test]
    fn exact_keyword_wins_even_against_a_perfect_file_match() {
        let candidates = Candidates {
            calc: None,
            exact: vec![item(Source::Command, "cmd:exit", 0)],
            others: vec![item(Source::File, "exit.txt", 10_000)],
        };
        assert_eq!(keys(&compose(candidates, BIG)), vec!["cmd:exit", "exit.txt"]);
    }

    #[test]
    fn apps_beat_files_of_the_same_tier_only() {
        let candidates = Candidates {
            calc: None,
            exact: vec![],
            others: vec![
                item(Source::File, "file", 4000),
                item(Source::App, "app", 4000),
                item(Source::File, "higher", 4400),
            ],
        };
        assert_eq!(keys(&compose(candidates, BIG)), vec!["app", "higher", "file"]);

        let candidates = Candidates {
            calc: None,
            exact: vec![],
            others: vec![item(Source::File, "exact file", 10_000), item(Source::App, "fuzzy app", 1000)],
        };
        assert_eq!(keys(&compose(candidates, BIG)), vec!["exact file", "fuzzy app"]);
    }

    #[test]
    fn ties_keep_producer_order() {
        let candidates = Candidates {
            calc: None,
            exact: vec![],
            others: vec![item(Source::File, "b", 5), item(Source::File, "a", 5), item(Source::File, "c", 5)],
        };
        assert_eq!(keys(&compose(candidates, BIG)), vec!["b", "a", "c"]);
    }

    #[test]
    fn duplicates_by_key_keep_the_first() {
        let candidates = Candidates {
            calc: None,
            exact: vec![item(Source::Command, "same", 0)],
            others: vec![item(Source::Recent, "same", 9999), item(Source::File, "other", 1)],
        };
        let out = compose(candidates, BIG);
        assert_eq!(keys(&out), vec!["same", "other"]);
        assert_eq!(out[0].source, Source::Command);
    }

    #[test]
    fn per_source_cap_lets_other_sources_in_before_the_rest() {
        let files: Vec<LauncherItem<u32>> =
            (0..20).map(|i| item(Source::File, &format!("f{i:02}"), 1000 + i)).collect();
        let apps = vec![item(Source::App, "a1", 10), item(Source::App, "a2", 9)];
        let candidates =
            Candidates { calc: None, exact: vec![], others: files.into_iter().chain(apps).collect() };
        let out = compose(candidates, Limits { max_total: 12, per_source: 8 });
        assert_eq!(out.len(), 12);
        let apps_in: Vec<&str> =
            out.iter().filter(|i| i.source == Source::App).map(|i| i.key.as_str()).collect();
        assert_eq!(apps_in, vec!["a1", "a2"], "apps are not crowded out by files");
        let files_in = out.iter().filter(|i| i.source == Source::File).count();
        assert_eq!(files_in, 10, "the second pass fills the room that is left");
    }

    #[test]
    fn per_source_cap_is_not_a_hard_limit_when_nothing_else_exists() {
        let files: Vec<LauncherItem<u32>> =
            (0..20).map(|i| item(Source::File, &format!("f{i}"), 100 - i)).collect();
        let candidates = Candidates { calc: None, exact: vec![], others: files };
        let out = compose(candidates, Limits { max_total: 12, per_source: 4 });
        assert_eq!(out.len(), 12);
        assert_eq!(out[0].key, "f0");
    }

    #[test]
    fn output_is_bounded_for_huge_input() {
        let others: Vec<LauncherItem<u32>> =
            (0..100_000).map(|i| item(Source::File, &format!("k{i}"), i % 7000)).collect();
        let exact: Vec<LauncherItem<u32>> =
            (0..1000).map(|i| item(Source::Web, &format!("w{i}"), 0)).collect();
        let candidates = Candidates { calc: Some(item(Source::Calc, "c", 0)), exact, others };
        let out = compose(candidates, Limits { max_total: 12, per_source: 8 });
        assert_eq!(out.len(), 12);
        assert_eq!(out[0].source, Source::Calc);
        assert!(out
            .iter()
            .all(|i| i.source == Source::Calc || i.source == Source::Web || i.source == Source::File));
    }

    #[test]
    fn zero_limits_and_zero_per_source() {
        let candidates = Candidates { calc: Some(item(Source::Calc, "c", 0)), exact: vec![], others: vec![] };
        assert!(compose(candidates, Limits { max_total: 0, per_source: 8 }).is_empty());

        let others = vec![item(Source::File, "x", 1), item(Source::File, "y", 2)];
        let candidates = Candidates { calc: None, exact: vec![], others };
        assert_eq!(keys(&compose(candidates, Limits { max_total: 5, per_source: 0 })), vec!["y", "x"]);
    }

    #[test]
    fn blank_input_order_favorites_recent_apps() {
        let favorites = vec![item(Source::Favorite, "fav1", 0), item(Source::Favorite, "shared", 0)];
        let recent = vec![item(Source::Recent, "shared", 0), item(Source::Recent, "rec1", 0)];
        let apps = vec![item(Source::App, "app1", 0), item(Source::App, "app2", 0)];
        let out = compose_blank(favorites, recent, apps, Limits { max_total: 12, per_source: 8 });
        assert_eq!(keys(&out), vec!["fav1", "shared", "rec1", "app1", "app2"]);
        assert_eq!(out[1].source, Source::Favorite, "the favorite wins the shared key");
    }

    #[test]
    fn blank_input_keeps_apps_when_favorites_are_many() {
        let favorites: Vec<LauncherItem<u32>> =
            (0..30).map(|i| item(Source::Favorite, &format!("fav{i}"), 0)).collect();
        let apps = vec![item(Source::App, "app1", 0)];
        let out = compose_blank(favorites, vec![], apps, Limits { max_total: 12, per_source: 6 });
        assert_eq!(out.len(), 12);
        assert!(out.iter().any(|i| i.key == "app1"));
        assert_eq!(out[0].key, "fav0");
    }

    #[test]
    fn blank_input_empty_lists() {
        let out: Vec<LauncherItem<u32>> = compose_blank(vec![], vec![], vec![], BIG);
        assert!(out.is_empty());
    }

    #[test]
    fn generic_payload_survives_composition() {
        #[derive(Debug, PartialEq)]
        struct Payload(String);
        let item = LauncherItem {
            source: Source::File,
            title: "t".into(),
            subtitle: "s".into(),
            score: 1,
            key: "k".into(),
            payload: Payload("C:\\x".into()),
        };
        let out = compose(Candidates { calc: None, exact: vec![], others: vec![item] }, BIG);
        assert_eq!(out[0].payload, Payload("C:\\x".into()));
    }
}
