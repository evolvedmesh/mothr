//! How the command palette finds and orders things: VS Code's rules (its `filters.ts` and
//! `commandsQuickAccess.ts`), over plain strings.

use std::cmp::Reverse;

/// The characters of a label that matched, by index.
pub type Hits = Vec<u32>;

fn lower(s: &str) -> Vec<char> {
    // One character stays one character, so the indices still name the label's.
    s.chars().map(|c| c.to_lowercase().next().unwrap_or(c)).collect()
}

fn separates(c: char) -> bool {
    c.is_whitespace() || "()[]{}<>`'\"-/;:,.?!“”’…".contains(c)
}

fn same(a: char, b: char) -> bool {
    a == b || (separates(a) && separates(b))
}

/// The next place a word starts (or a separator sits) from `from` on.
fn next_word(target: &[char], from: usize) -> usize {
    (from..target.len()).find(|&i| separates(target[i]) || (i > 0 && separates(target[i - 1]))).unwrap_or(target.len())
}

fn words_from(word: &[char], target: &[char], w: usize, t: usize, budget: &mut u32) -> Option<Hits> {
    if w == word.len() {
        return Some(vec![]);
    }
    if t >= target.len() || *budget == 0 || !same(word[w], target[t]) {
        return None;
    }
    *budget -= 1;
    let mut next = t + 1;
    let mut rest = words_from(word, target, w + 1, next, budget);
    while rest.is_none() {
        next = next_word(target, next);
        if next >= target.len() {
            break;
        }
        rest = words_from(word, target, w + 1, next, budget);
        next += 1;
    }
    let mut rest = rest?;
    rest.push(t as u32);
    Some(rest)
}

/// `query` as the starts of words, in order: "nch" and "new ch" both find "New Chat".
fn match_words(query: &[char], target: &[char]) -> Option<Hits> {
    let mut at = 0;
    while at < target.len() {
        // Long repetitive labels could otherwise be tried in very many ways.
        if let Some(mut hits) = words_from(query, target, 0, at, &mut 4000) {
            hits.reverse();
            return Some(hits);
        }
        at = next_word(target, at + 1);
    }
    None
}

fn match_substring(query: &[char], target: &[char]) -> Option<Hits> {
    let at = target.windows(query.len()).position(|w| w == query)?;
    Some((at as u32..(at + query.len()) as u32).collect())
}

/// Whether `query` finds `label`, as VS Code's palette decides it: the start of the label, the
/// starts of its words, or any stretch of it.
pub fn matches(query: &str, label: &str) -> Option<Hits> {
    let (query, target) = (lower(query.trim()), lower(label));
    if query.is_empty() {
        return Some(vec![]);
    }
    if target.starts_with(&query) {
        return Some((0..query.len() as u32).collect());
    }
    match_words(&query, &target).or_else(|| match_substring(&query, &target))
}

/// Whether every word of `query` is somewhere in one of `texts`, in any order.
pub fn has_all_words(query: &str, texts: &[&str]) -> bool {
    let texts: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
    query.split_whitespace().map(str::to_lowercase).all(|w| texts.iter().any(|t| t.contains(&w)))
}

/// What a command is searched by.
pub struct Candidate<'a> {
    pub id: &'a str,
    /// "Category: Title".
    pub label: &'a str,
    pub aliases: &'a [String],
    /// What else describes it; only finds it as a similar command.
    pub about: &'a [&'a str],
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Group {
    Recent,
    Other,
    Similar,
}

/// One command found: which, where it goes, and what to highlight in its label.
#[derive(PartialEq, Debug)]
pub struct Found {
    pub index: usize,
    pub group: Group,
    pub hits: Hits,
}

/// How loosely `query` names a command it found: 0 its whole name, 1 what any label match is (so
/// those stay in alphabetical order, as in VS Code), 2 words spread over one of its other names.
fn looseness(query: &str, c: &Candidate) -> u8 {
    let query = query.to_lowercase();
    let title = c.label.split_once(": ").map_or(c.label, |(_, t)| t);
    let named = |n: &str| n.trim_end_matches('…').to_lowercase() == query;
    if named(c.label) || named(title) || named(c.id) || c.aliases.iter().any(|a| named(a)) {
        0
    } else if matches(&query, c.label).is_some() || c.aliases.iter().any(|a| a.to_lowercase().contains(&query)) {
        1
    } else {
        2
    }
}

/// The commands `query` finds, in the order to list them: the recently used first (the last used
/// on top), then the others by name (one called exactly that on top), then those that only
/// resemble it.
pub fn commands(query: &str, all: &[Candidate], history: &[String]) -> Vec<Found> {
    let query = query.trim();
    let mut found: Vec<(Found, (u8, usize, String))> = vec![];
    for (index, c) in all.iter().enumerate() {
        let recent = history.iter().position(|h| h == c.id);
        let hits = matches(query, c.label).or_else(|| (c.id.eq_ignore_ascii_case(query) || c.aliases.iter().any(|a| matches(query, a).is_some())).then(Vec::new));
        let (group, hits) = match (hits, recent) {
            (Some(hits), Some(_)) => (Group::Recent, hits),
            (Some(hits), None) => (Group::Other, hits),
            (None, _) if query.chars().count() > 2 => {
                let texts: Vec<&str> = std::iter::once(c.label).chain(c.aliases.iter().map(String::as_str)).chain(c.about.iter().copied()).collect();
                if !has_all_words(query, &texts) {
                    continue;
                }
                (Group::Similar, vec![])
            }
            _ => continue,
        };
        let key = match group {
            Group::Recent => (0, recent.unwrap_or(0), String::new()),
            Group::Other => (1, looseness(query, c).into(), c.label.to_lowercase()),
            Group::Similar => (2, 0, c.label.to_lowercase()),
        };
        found.push((Found { index, group, hits }, key));
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));
    found.into_iter().map(|(f, _)| f).collect()
}

/// The items of a list (chats, or the values of a setting) `query` finds, best first; ones that
/// match as well keep their order. Each is its label and a line about it.
pub fn items(query: &str, all: &[(&str, &str)]) -> Vec<(usize, Hits)> {
    let query = query.trim();
    let mut found: Vec<(Reverse<u8>, usize, Hits)> = all
        .iter()
        .enumerate()
        .filter_map(|(i, (label, detail))| {
            let hits = matches(query, label);
            let score = match &hits {
                _ if query.is_empty() => 0,
                Some(h) if h.first() == Some(&0) => 3,
                Some(_) => 2,
                None if has_all_words(query, &[label, detail]) => 1,
                None => return None,
            };
            Some((Reverse(score), i, hits.unwrap_or_default()))
        })
        .collect();
    found.sort_by_key(|(score, i, _)| (*score, *i));
    found.into_iter().map(|(_, i, hits)| (i, hits)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels<'a>(all: &'a [&'a str]) -> Vec<Candidate<'a>> {
        all.iter().map(|l| Candidate { id: l, label: l, aliases: &[], about: &[] }).collect()
    }

    fn found(query: &str, all: &[&str], history: &[&str]) -> Vec<(String, Group)> {
        let history: Vec<String> = history.iter().map(|h| h.to_string()).collect();
        commands(query, &labels(all), &history).into_iter().map(|f| (all[f.index].to_string(), f.group)).collect()
    }

    #[test]
    fn finds_by_prefix_word_starts_and_substring() {
        assert_eq!(matches("chat", "Chat: New Chat"), Some(vec![0, 1, 2, 3]));
        assert_eq!(matches("cnc", "Chat: New Chat"), Some(vec![0, 6, 10]));
        assert_eq!(matches("new ch", "Chat: New Chat"), Some(vec![6, 7, 8, 9, 10, 11]));
        assert_eq!(matches("hat: n", "Chat: New Chat"), Some(vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(matches("nwe", "Chat: New Chat"), None);
        assert_eq!(matches("", "Chat"), Some(vec![]));
        assert_eq!(matches("chats", "Chat"), None);
    }

    #[test]
    fn a_label_that_repeats_itself_stays_quick() {
        let label = "a ".repeat(200);
        assert_eq!(matches(&format!("{}b", "a".repeat(40)), &label), None);
    }

    #[test]
    fn recent_commands_come_first_then_the_alphabet() {
        let all = ["View: Zoom In", "Chat: New Chat", "Agents: Rescan"];
        assert_eq!(
            found("", &all, &["View: Zoom In"]),
            vec![("View: Zoom In".into(), Group::Recent), ("Agents: Rescan".into(), Group::Other), ("Chat: New Chat".into(), Group::Other)]
        );
        assert_eq!(found("", &all, &["Chat: New Chat", "View: Zoom In"])[..2], [("Chat: New Chat".into(), Group::Recent), ("View: Zoom In".into(), Group::Recent)]);
    }

    #[test]
    fn words_in_another_order_are_similar_commands() {
        let all = ["Settings: Color Theme", "Chat: New Chat"];
        assert_eq!(found("theme settings", &all, &[]), vec![("Settings: Color Theme".into(), Group::Similar)]);
        assert!(found("zzz", &all, &[]).is_empty());
    }

    #[test]
    fn aliases_and_descriptions_find_a_command() {
        let aliases = ["Toggle Reasoning".to_string()];
        let all = [Candidate { id: "thinking", label: "Settings: Turn Off Show Reasoning", aliases: &aliases, about: &["The collapsed lines in a chat"] }];
        assert_eq!(commands("toggle rea", &all, &[])[0].group, Group::Other);
        assert_eq!(commands("collapsed", &all, &[])[0].group, Group::Similar);
        assert_eq!(commands("THINKING", &all, &[])[0].group, Group::Other);
    }

    #[test]
    fn a_command_called_exactly_that_comes_before_looser_ones() {
        let (tags, graph) = (["Toggle Tags in the Git Graph".to_string()], ["Toggle Git Graph".to_string()]);
        let all = [
            Candidate { id: "tags", label: "Settings: Turn Off Tags in the Git Graph", aliases: &tags, about: &[] },
            Candidate { id: "graph", label: "View: Show Git Graph", aliases: &graph, about: &[] },
        ];
        for query in ["toggle git graph", "toggle git gr", "show git graph"] {
            assert_eq!(commands(query, &all, &[])[0].index, 1, "{query}");
        }
        // Both labels match: the alphabet decides.
        assert_eq!(commands("git graph", &all, &[])[0].index, 0);
    }

    #[test]
    fn items_rank_label_starts_over_the_rest() {
        let all = [("Fix the upload test", "web"), ("Upload images", "api"), ("Release notes", "upload")];
        let order: Vec<usize> = items("upload", &all).into_iter().map(|(i, _)| i).collect();
        assert_eq!(order, vec![1, 0, 2]);
        assert_eq!(items("", &all).len(), 3);
    }
}
