//! Commit messages as the git graph shows them: emoji for their shortcodes, the common inline
//! Markdown, and links for addresses, issue numbers and commits.

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Bold,
    Italic,
    Code,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Url(String),
    /// The full hash of a commit in the graph.
    Commit(String),
}

/// Text with its Markdown signs taken out, and what they meant.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Rich {
    pub text: String,
    pub marks: Vec<(Range<usize>, Mark)>,
    pub links: Vec<(Range<usize>, Link)>,
}

/// Read `src`. `web` is the repo's page (for `#123`), `commit` finds a commit by a short hash.
pub fn rich(src: &str, web: Option<&Web>, commit: &dyn Fn(&str) -> Option<String>) -> Rich {
    let src = emoji(src);
    let mut out = Rich::default();
    let mut rest = src.as_str();
    // The last character written, to tell the start of a word from its middle.
    let mut before = ' ';
    while let Some(c) = rest.chars().next() {
        let word_start = !before.is_alphanumeric();
        if c == '`' && let Some(end) = rest[1..].find(['`', '\n']).filter(|e| *e > 0 && rest[1 + e..].starts_with('`')) {
            mark(&mut out, &rest[1..1 + end], Mark::Code);
            rest = &rest[end + 2..];
            before = '`';
            continue;
        }
        if word_start && (c == '*' || c == '_') {
            let double = rest[1..].starts_with(c);
            let sign = &rest[..if double { 2 } else { 1 }];
            if let Some(inner) = enclosed(&rest[sign.len()..], sign) {
                mark(&mut out, inner, if double { Mark::Bold } else { Mark::Italic });
                rest = &rest[sign.len() * 2 + inner.len()..];
                before = c;
                continue;
            }
            // Signs that open nothing are text, all of them: the second `*` of `**/*.rs` is no
            // start of its own.
            let run = rest.len() - rest.trim_start_matches(c).len();
            out.text.push_str(&rest[..run]);
            rest = &rest[run..];
            before = c;
            continue;
        }
        if word_start && (rest.starts_with("https://") || rest.starts_with("http://")) {
            let end = rest.find(|c: char| c.is_whitespace() || "<>\"`".contains(c)).unwrap_or(rest.len());
            let url = rest[..end].trim_end_matches(['.', ',', ';', ':', '!', '?', ')', ']', '\'', '*']);
            link(&mut out, url, Link::Url(url.into()));
            rest = &rest[url.len()..];
            before = '/';
            continue;
        }
        if word_start && c == '#' && let Some(web) = web {
            let digits = rest[1..].bytes().take_while(u8::is_ascii_digit).count();
            if (1..=9).contains(&digits) && !rest[1 + digits..].starts_with(|c: char| c.is_alphanumeric()) {
                link(&mut out, &rest[..1 + digits], Link::Url(web.issue(&rest[1..1 + digits])));
                rest = &rest[1 + digits..];
                before = '0';
                continue;
            }
        }
        if word_start && c.is_ascii_hexdigit() {
            let len = rest.bytes().take_while(|b| b.is_ascii_alphanumeric()).count();
            let word = &rest[..len];
            if (7..=40).contains(&len) && word.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) && let Some(full) = commit(word) {
                link(&mut out, word, Link::Commit(full));
                rest = &rest[len..];
                before = 'a';
                continue;
            }
        }
        out.text.push(c);
        before = c;
        rest = &rest[c.len_utf8()..];
    }
    out
}

fn mark(out: &mut Rich, text: &str, m: Mark) {
    let from = out.text.len();
    out.text.push_str(text);
    out.marks.push((from..out.text.len(), m));
}

fn link(out: &mut Rich, text: &str, l: Link) {
    let from = out.text.len();
    out.text.push_str(text);
    out.links.push((from..out.text.len(), l));
}

/// What `sign` encloses at the start of `rest`: on one line, not starting or ending with a
/// space, and with the closing sign at the end of a word.
fn enclosed<'a>(rest: &'a str, sign: &str) -> Option<&'a str> {
    let line = rest.lines().next()?;
    if line.starts_with(char::is_whitespace) || line.starts_with(sign) {
        return None;
    }
    line.match_indices(sign)
        .find(|(i, _)| *i > 0 && !line[..*i].ends_with(char::is_whitespace) && !line[i + sign.len()..].starts_with(|c: char| c.is_alphanumeric() || sign.starts_with(c)))
        .map(|(i, _)| &line[..i])
}

/// `:bug:` and the like as emoji; anything unknown stays as it is.
pub fn emoji(src: &str) -> String {
    if !src.contains(':') {
        return src.to_string();
    }
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(i) = rest.find(':') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let name = &after[..after.bytes().take_while(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'_').count()];
        match EMOJI.iter().find(|(n, _)| *n == name).filter(|_| after[name.len()..].starts_with(':')) {
            Some((_, e)) => {
                out.push_str(e);
                rest = &after[name.len() + 1..];
            }
            None => {
                out.push(':');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The shortcodes of the gitmoji convention, and a few that are common in commits.
const EMOJI: &[(&str, &str)] = &[
    ("adhesive_bandage", "🩹"), ("alembic", "⚗️"), ("alien", "👽️"), ("ambulance", "🚑️"), ("apple", "🍎"), ("arrow_down", "⬇️"), ("arrow_up", "⬆️"), ("art", "🎨"),
    ("beers", "🍻"), ("bento", "🍱"), ("bookmark", "🔖"), ("boom", "💥"), ("bricks", "🧱"), ("bug", "🐛"), ("building_construction", "🏗️"), ("bulb", "💡"),
    ("busts_in_silhouette", "👥"), ("camera_flash", "📸"), ("card_file_box", "🗃️"), ("chart_with_upwards_trend", "📈"), ("checkered_flag", "🏁"), ("children_crossing", "🚸"),
    ("clown_face", "🤡"), ("coffin", "⚰️"), ("construction", "🚧"), ("construction_worker", "👷"), ("dizzy", "💫"), ("egg", "🥚"), ("fire", "🔥"), ("globe_with_meridians", "🌐"),
    ("goal_net", "🥅"), ("green_apple", "🍏"), ("green_heart", "💚"), ("hammer", "🔨"), ("heavy_minus_sign", "➖"), ("heavy_plus_sign", "➕"), ("iphone", "📱"), ("label", "🏷️"),
    ("lipstick", "💄"), ("lock", "🔒️"), ("loud_sound", "🔊"), ("mag", "🔍️"), ("memo", "📝"), ("money_with_wings", "💸"), ("monocle_face", "🧐"), ("mute", "🔇"),
    ("necktie", "👔"), ("package", "📦️"), ("page_facing_up", "📄"), ("passport_control", "🛂"), ("pencil", "📝"), ("pencil2", "✏️"), ("penguin", "🐧"), ("poop", "💩"),
    ("pushpin", "📌"), ("recycle", "♻️"), ("rewind", "⏪️"), ("robot", "🤖"), ("rocket", "🚀"), ("rotating_light", "🚨"), ("safety_vest", "🦺"), ("see_no_evil", "🙈"),
    ("seedling", "🌱"), ("sparkles", "✨"), ("speech_balloon", "💬"), ("stethoscope", "🩺"), ("tada", "🎉"), ("technologist", "🧑‍💻"), ("test_tube", "🧪"), ("thread", "🧵"),
    ("triangular_flag_on_post", "🚩"), ("truck", "🚚"), ("twisted_rightwards_arrows", "🔀"), ("wastebasket", "🗑️"), ("wheelchair", "♿️"), ("white_check_mark", "✅"),
    ("wrench", "🔧"), ("zap", "⚡️"),
];

/// A repo's page on the site that hosts it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Web {
    pub host: Host,
    /// `https://github.com/owner/repo`.
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    GitHub,
    GitLab,
    Bitbucket,
}

impl Host {
    pub fn label(self) -> &'static str {
        match self {
            Host::GitHub => "GitHub",
            Host::GitLab => "GitLab",
            Host::Bitbucket => "Bitbucket",
        }
    }
}

impl Web {
    /// From a remote's address (`git@github.com:owner/repo.git`, `https://…`, `ssh://…`), for
    /// the hosts whose pages Mothr knows.
    pub fn of(remote: &str) -> Option<Self> {
        let (host, path) = match remote.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?,
            None => remote.split_once(':')?,
        };
        // Neither a login nor a port belongs in the page's address.
        let host = host.rsplit('@').next()?.split(':').next()?;
        let kind = if host.contains("github") {
            Host::GitHub
        } else if host.contains("gitlab") {
            Host::GitLab
        } else if host == "bitbucket.org" {
            Host::Bitbucket
        } else {
            return None;
        };
        let path = path.trim_matches('/').trim_end_matches(".git");
        (path.contains('/')).then(|| Web { host: kind, url: format!("https://{host}/{path}") })
    }

    fn issue(&self, n: &str) -> String {
        match self.host {
            Host::GitLab => format!("{}/-/issues/{n}", self.url),
            _ => format!("{}/issues/{n}", self.url),
        }
    }

    pub fn commit(&self, hash: &str) -> String {
        match self.host {
            Host::GitHub => format!("{}/commit/{hash}", self.url),
            Host::GitLab => format!("{}/-/commit/{hash}", self.url),
            Host::Bitbucket => format!("{}/commits/{hash}", self.url),
        }
    }

    /// The form for a new pull request of `branch`.
    pub fn new_pull_request(&self, branch: &str) -> String {
        let b = crate::repo::encode(branch);
        match self.host {
            Host::GitHub => format!("{}/compare/{b}?expand=1", self.url),
            Host::GitLab => format!("{}/-/merge_requests/new?merge_request%5Bsource_branch%5D={b}", self.url),
            Host::Bitbucket => format!("{}/pull-requests/new?source={b}", self.url),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(s: &str) -> Rich {
        let web = Web::of("git@github.com:o/r.git");
        rich(s, web.as_ref(), &|h| h.starts_with("abc1234").then(|| "abc1234fff".to_string()))
    }

    #[test]
    fn markdown_loses_its_signs_and_keeps_its_meaning() {
        let r = read("fix: **really** use `a*b*c` and *not* this");
        assert_eq!(r.text, "fix: really use a*b*c and not this");
        let marked: Vec<(&str, Mark)> = r.marks.iter().map(|(x, m)| (&r.text[x.clone()], *m)).collect();
        assert_eq!(marked, [("really", Mark::Bold), ("a*b*c", Mark::Code), ("not", Mark::Italic)]);
    }

    #[test]
    fn what_only_looks_like_markdown_is_left_alone() {
        for s in ["snake_case_name and __init", "2 * 3 * 4", "a ` b", "**", "* item\n* item", "glob **/*.rs", "``", "é*x"] {
            let r = read(s);
            assert_eq!((r.text.as_str(), r.marks.len()), (s, 0), "{s}");
        }
    }

    #[test]
    fn links() {
        let r = read("Merge (#12), see https://x.org/a?b=1. Reverts abc1234, not deadbee or a#5");
        let got: Vec<(&str, Link)> = r.links.iter().map(|(x, l)| (&r.text[x.clone()], l.clone())).collect();
        assert_eq!(
            got,
            [
                ("#12", Link::Url("https://github.com/o/r/issues/12".into())),
                ("https://x.org/a?b=1", Link::Url("https://x.org/a?b=1".into())),
                ("abc1234", Link::Commit("abc1234fff".into())),
            ]
        );
    }

    #[test]
    fn shortcodes_become_emoji() {
        assert_eq!(emoji(":bug: fix: a::b :nope: 12:30 :sparkles:"), "🐛 fix: a::b :nope: 12:30 ✨");
    }

    #[test]
    fn repo_pages() {
        for (remote, page) in [
            ("git@github.com:o/r.git", Some("https://github.com/o/r")),
            ("https://user:secret@github.com/o/r.git", Some("https://github.com/o/r")),
            ("ssh://git@gitlab.example.org:2222/g/s/r.git", Some("https://gitlab.example.org/g/s/r")),
            ("/srv/git/r.git", None),
            ("C:\\repos\\r", None),
        ] {
            assert_eq!(Web::of(remote).map(|w| w.url).as_deref(), page, "{remote}");
        }
        assert_eq!(Web::of("git@github.com:o/r").unwrap().new_pull_request("feat/a b"), "https://github.com/o/r/compare/feat/a%20b?expand=1");
    }
}
