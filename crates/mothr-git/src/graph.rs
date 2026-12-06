//! Lanes for drawing history as a graph.
//!
//! Rows are commits, newest first. Each row has a node in one column, lines coming into it from
//! above (`up`), lines leaving it downward to its parents (`down`) and lines that just pass by
//! (`pass`). A lane keeps its color from where it starts to where it ends.

use crate::Commit;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Lane {
    pub col: usize,
    pub color: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct GraphRow {
    /// The column of the commit's node, and its color.
    pub node: usize,
    pub color: u8,
    /// Lines from the top edge to the node: the lanes that were waiting for this commit.
    pub up: Vec<Lane>,
    /// Lines from the node to the bottom edge: one per parent.
    pub down: Vec<Lane>,
    /// Lines straight through.
    pub pass: Vec<Lane>,
    /// Columns this row uses.
    pub cols: usize,
}

/// Lanes for `commits`, which must be in the order `git log --date-order` gives (children before
/// parents).
pub fn layout(commits: &[Commit]) -> Vec<GraphRow> {
    // What each lane waits for: the hash of the commit that continues it, and its color.
    let mut lanes: Vec<Option<(&str, u8)>> = vec![];
    let mut next_color = 0u8;
    let take_color = |next: &mut u8| {
        let c = *next;
        *next = next.wrapping_add(1);
        c
    };
    let mut rows = Vec::with_capacity(commits.len());
    for c in commits {
        let mine: Vec<usize> = lanes.iter().enumerate().filter(|(_, l)| l.is_some_and(|(h, _)| h == c.hash)).map(|(i, _)| i).collect();
        let (node, color) = match mine.first() {
            Some(&i) => (i, lanes[i].map(|l| l.1).unwrap_or(0)),
            None => {
                let i = first_free(&mut lanes);
                (i, take_color(&mut next_color))
            }
        };
        let up: Vec<Lane> = mine.iter().map(|&i| Lane { col: i, color: lanes[i].map(|l| l.1).unwrap_or(color) }).collect();
        let pass: Vec<Lane> = lanes.iter().enumerate().filter(|(i, l)| l.is_some() && !mine.contains(i)).map(|(i, l)| Lane { col: i, color: l.map(|l| l.1).unwrap_or(0) }).collect();
        for &i in &mine {
            lanes[i] = None;
        }
        let mut down = vec![];
        for (n, p) in c.parents.iter().enumerate() {
            if let Some(i) = lanes.iter().position(|l| l.is_some_and(|(h, _)| h == p)) {
                // Already waited for: join that lane.
                down.push(Lane { col: i, color: lanes[i].map(|l| l.1).unwrap_or(0) });
                continue;
            }
            let (col, col_color) = if n == 0 {
                (node, color)
            } else {
                (first_free(&mut lanes), take_color(&mut next_color))
            };
            while lanes.len() <= col {
                lanes.push(None);
            }
            lanes[col] = Some((p.as_str(), col_color));
            down.push(Lane { col, color: col_color });
        }
        while lanes.last().is_some_and(Option::is_none) {
            lanes.pop();
        }
        let cols = up.iter().chain(&pass).chain(&down).map(|l| l.col).chain([node]).max().unwrap_or(0) + 1;
        rows.push(GraphRow { node, color, up, down, pass, cols });
    }
    rows
}

fn first_free(lanes: &mut Vec<Option<(&str, u8)>>) -> usize {
    match lanes.iter().position(Option::is_none) {
        Some(i) => i,
        None => {
            lanes.push(None);
            lanes.len() - 1
        }
    }
}
