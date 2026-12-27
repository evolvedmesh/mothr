//! Where the git graph draws history: a column and a color for every commit, and the lines
//! between them.
//!
//! Every branch is followed as one line, from its newest commit down its first parents, before
//! the next one is placed. A branch started earlier (one with newer commits, or the checked-out
//! work at the top) sits further left, and in each row a line takes the leftmost column still
//! free there. So a line moves left as soon as the ones beside it have ended, and the graph is
//! never wider than the lines really running side by side. A merge joins the line of the branch
//! it merged where that is already drawn. A color is used again once its line has ended.
//!
//! The result matches what VS Code's Git Graph shows for the same history (`lanes_fixtures/`
//! holds recordings of what it drew for random histories; the code here is Mothr's own).

use std::collections::HashMap;

/// A commit's dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Node {
    pub col: usize,
    /// Which color, counted from 0; the view has a palette and wraps around.
    pub color: usize,
    /// The line it is on: an index into [`Lanes::lines`].
    pub line: usize,
}

/// One row's worth of a line: from a row to the one below it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step {
    pub row: usize,
    pub from: usize,
    pub to: usize,
    /// When the space between the two rows is taller than a row (a commit's details are open
    /// there), change columns at its top instead of its bottom.
    pub early: bool,
}

/// A branch: its steps from top to bottom, with those of the merges into other branches that
/// were drawn as part of it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Line {
    pub color: usize,
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lanes {
    pub nodes: Vec<Node>,
    pub lines: Vec<Line>,
    /// Columns in use.
    pub cols: usize,
}

/// What a row's taken columns lead to: the row of a parent, and the line that goes there.
type Leads = Vec<(usize, usize)>;

/// A row past the last one: the parents that aren't loaded.
const BELOW: usize = usize::MAX;

struct Tracer {
    /// The parents of each row that still need a line, first parent first.
    parents: Vec<Vec<usize>>,
    /// How many of them have one.
    drawn: Vec<usize>,
    placed: Vec<Option<Node>>,
    taken: Vec<Leads>,
    lines: Vec<Line>,
    /// The row each color was last used in.
    color_ends: Vec<usize>,
}

impl Tracer {
    fn next_parent(&self, row: usize) -> Option<usize> {
        self.parents[row].get(self.drawn[row]).copied()
    }

    fn line_of(&self, row: usize) -> Option<usize> {
        self.placed.get(row).copied().flatten().map(|n| n.line)
    }

    /// Take `col` in `row` for a line to `parent`, unless a line is there already.
    fn take(&mut self, row: usize, col: usize, parent: usize, line: usize) {
        if col == self.taken[row].len() {
            self.taken[row].push((parent, line));
        }
    }

    fn color_from(&mut self, row: usize) -> usize {
        match self.color_ends.iter().position(|end| *end < row) {
            Some(c) => c,
            None => {
                self.color_ends.push(0);
                self.color_ends.len() - 1
            }
        }
    }

    /// Both ends are drawn already: connect a merge to the branch it merged.
    fn join(&mut self, start: usize, parent: usize, line: usize) {
        let mut col = self.placed[start].map(|n| n.col).unwrap_or(0);
        for row in start + 1..self.parents.len() {
            let there = self.taken[row].iter().position(|t| *t == (parent, line));
            let to = there.unwrap_or(self.taken[row].len());
            let early = if there.is_none() && row != parent { col < to } else { true };
            self.lines[line].steps.push(Step { row: row - 1, from: col, to, early });
            self.take(row, to, parent, line);
            col = to;
            if there.is_some() {
                break;
            }
        }
        self.drawn[start] += 1;
    }

    /// Follow a branch down its first parents until it reaches one that is on another branch.
    fn follow(&mut self, start: usize) {
        let color = self.color_from(start);
        let line = self.lines.len();
        self.lines.push(Line { color, steps: vec![] });
        let mut col = self.placed[start].map(|n| n.col).unwrap_or(self.taken[start].len());
        let mut at = start;
        self.placed[start].get_or_insert(Node { col, color, line });
        self.take(start, col, start, line);
        let mut parent = self.next_parent(start);
        let mut end = start;
        if parent.is_some() {
            for row in start + 1..self.parents.len() {
                end = row;
                let goal = parent == Some(row);
                let met = goal.then(|| self.placed[row]).flatten();
                let to = met.map(|n| n.col).unwrap_or(self.taken[row].len());
                self.lines[line].steps.push(Step { row: row - 1, from: col, to, early: col < to });
                self.take(row, to, parent.unwrap_or(BELOW), line);
                col = to;
                if goal {
                    self.drawn[at] += 1;
                    self.placed[row].get_or_insert(Node { col, color, line });
                    at = row;
                    parent = self.next_parent(row);
                    if parent.is_none() || met.is_some() {
                        break;
                    }
                }
            }
            if parent == Some(BELOW) && end + 1 == self.parents.len() {
                // It runs off the end of what is loaded.
                self.drawn[at] += 1;
            }
        }
        self.color_ends[color] = end;
    }
}

/// Lay out `rows`, newest first and children before their parents: each a commit's id and its
/// parents' ids.
pub fn lanes(rows: &[(&str, Vec<&str>)]) -> Lanes {
    let at: HashMap<&str, usize> = rows.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
    let parents: Vec<Vec<usize>> = rows
        .iter()
        .enumerate()
        // A parent above its child would never be reached (dates can lie; git's order doesn't).
        .map(|(row, (_, ps))| ps.iter().map(|p| at.get(p).copied().filter(|p| *p > row).unwrap_or(BELOW)).collect())
        .collect();
    let n = rows.len();
    let mut t = Tracer { drawn: vec![0; n], placed: vec![None; n], taken: vec![vec![]; n], parents, lines: vec![], color_ends: vec![] };
    let mut row = 0;
    while row < n {
        match (t.next_parent(row), t.placed[row]) {
            (None, Some(_)) => row += 1,
            (Some(p), Some(_)) if t.parents[row].len() > 1 && t.line_of(p).is_some() => {
                let line = t.line_of(p).unwrap_or(0);
                t.join(row, p, line);
            }
            _ => t.follow(row),
        }
    }
    let cols = t.taken.iter().map(Vec::len).max().unwrap_or(0);
    Lanes { nodes: t.placed.into_iter().map(Option::unwrap_or_default).collect(), lines: t.lines, cols }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What Git Graph drew: `n <col> <color> <parents>` per commit, `l <row> <from> <to> <color>`
    /// per step of a line.
    fn check(name: &str, text: &str) {
        let nodes: Vec<Vec<&str>> = text.lines().filter_map(|l| l.strip_prefix("n ")).map(|l| l.split(' ').collect()).collect();
        let ids: Vec<String> = (0..nodes.len()).map(|i| i.to_string()).collect();
        let rows: Vec<(&str, Vec<&str>)> = nodes.iter().zip(&ids).map(|(n, id)| (id.as_str(), n[2].split(',').filter(|p| *p != "-").collect())).collect();
        let got = lanes(&rows);
        for (i, n) in nodes.iter().enumerate() {
            assert_eq!((got.nodes[i].col.to_string(), (got.nodes[i].color % 12).to_string()), (n[0].to_string(), n[1].to_string()), "{name}: commit {i}");
        }
        let mut want: Vec<String> = text.lines().filter_map(|l| l.strip_prefix("l ")).map(String::from).collect();
        let mut lines: Vec<String> = got.lines.iter().flat_map(|l| l.steps.iter().map(move |s| format!("{} {} {} {}", s.row, s.from, s.to, l.color % 12))).collect();
        want.sort();
        lines.sort();
        // Straight stretches drawn twice on top of each other look like one.
        want.dedup();
        lines.dedup();
        assert_eq!(lines, want, "{name}: lines");
    }

    #[test]
    fn matches_the_reference_recordings() {
        for (name, text) in [
            ("rand1", include_str!("lanes_fixtures/rand1.txt")),
            ("rand2", include_str!("lanes_fixtures/rand2.txt")),
            ("rand3", include_str!("lanes_fixtures/rand3.txt")),
            ("rand4", include_str!("lanes_fixtures/rand4.txt")),
            ("rand5", include_str!("lanes_fixtures/rand5.txt")),
            ("rand6", include_str!("lanes_fixtures/rand6.txt")),
            ("rand7", include_str!("lanes_fixtures/rand7.txt")),
            ("rand8", include_str!("lanes_fixtures/rand8.txt")),
        ] {
            check(name, text);
        }
        // `MOTHR_LANES_FIXTURE=<file>`: one more recording, of a repo that isn't public.
        if let Ok(f) = std::env::var("MOTHR_LANES_FIXTURE") {
            check(&f, &std::fs::read_to_string(&f).unwrap());
        }
    }

    #[test]
    fn a_merge_and_its_branch() {
        // m merges b into a; both come from r.
        let l = lanes(&[("m", vec!["a", "b"]), ("b", vec!["r"]), ("a", vec!["r"]), ("r", vec![])]);
        assert_eq!(l.nodes.iter().map(|n| n.col).collect::<Vec<_>>(), [0, 1, 0, 0]);
        assert_eq!(l.cols, 2);
        assert_eq!(l.lines.len(), 2);
        assert!(l.lines[1].steps[0].early, "leaves the merge right away");
        assert!(!l.lines[1].steps.last().unwrap().early, "and comes back only at the end");
    }

    #[test]
    fn parents_that_are_not_loaded_or_out_of_order_end_it() {
        let l = lanes(&[("a", vec!["gone", "gone too"]), ("b", vec!["a"]), ("c", vec![])]);
        assert_eq!(l.nodes.len(), 3);
        assert!(lanes(&[]).nodes.is_empty());
    }
}
