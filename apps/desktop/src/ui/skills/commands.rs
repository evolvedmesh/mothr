//! The skill library, for the command palette. It is there from any page; what goes on in the
//! Skills page (searching, installing) opens it.

use super::*;
use crate::ui::palette::{Commands, not_empty};
use crate::ui::workspace::Workspace;

const C: &str = "Skills";

/// A repo, link or folder skills can come from.
fn a_source(text: &str) -> Option<&'static str> {
    not_empty(text).or_else(|| SkillSource::parse(text).err().map(|_| "Type owner/repo, a link or a folder"))
}

impl SkillsPage {
    pub fn commands(this: &Entity<Self>, ws: &Entity<Workspace>, out: &mut Commands, cx: &App) {
        let page = this.read(cx);
        let store = page.store.clone();
        let s = store.read(cx);
        let local = s.hub.is_local();
        let open = |f: fn(&mut SkillsPage, &mut Window, &mut Context<SkillsPage>)| {
            let (ws, page) = (ws.downgrade(), this.downgrade());
            move |window: &mut Window, cx: &mut App| {
                ws.update(cx, |w, cx| w.open_skills(window, cx)).ok();
                page.update(cx, |p, cx| f(p, window, cx)).ok();
            }
        };
        out.add(C, "Show Installed Skills", open(|p, _, cx| p.set_tab(Tab::Installed, cx)));
        out.add(C, "Discover Skills", open(|p, window, cx| p.open_discover(None, window, cx))).alias("Browse Skills").alias("Find Skills");
        let (w, me) = (ws.downgrade(), this.downgrade());
        out.ask(C, "Search for Skills…", "What the skill should do", "", not_empty, move |text, window, cx| {
            w.update(cx, |w, cx| w.open_skills(window, cx)).ok();
            me.update(cx, |p, cx| {
                p.stop_browsing(window, cx);
                p.open_discover(Some(&format!("search:{}", text.trim())), window, cx);
            })
            .ok();
        });
        let (w, me) = (ws.downgrade(), this.downgrade());
        out.pick(C, "Browse a Skill Repo…", "Which repo", move |out, _, _| {
            for c in POPULAR_SKILLS {
                let (w, me) = (w.clone(), me.clone());
                out.add("", c.title, move |window, cx| {
                    w.update(cx, |w, cx| w.open_skills(window, cx)).ok();
                    me.update(cx, |p, cx| p.open_discover(Some(c.repo), window, cx)).ok();
                })
                .detail(c.blurb)
                .about(c.repo);
            }
        });
        let me = this.downgrade();
        out.ask(C, "Install Skills From…", "owner/repo, a link or a folder", "", a_source, move |text, window, cx| {
            if let Ok(source) = SkillSource::parse(&text) {
                me.update(cx, |p, cx| p.install(source, window, cx)).ok();
            }
        })
        .alias("Add Skill");
        if local {
            out.on(this, C, "Install Skills From a Folder…", |p, window, cx| p.choose_folder(window, cx));
            let dir = s.hub.skills_dir();
            out.add(C, "Open the Skill Library's Folder", move |_, cx| {
                let _ = std::fs::create_dir_all(&dir);
                cx.open_url(&format!("file://{}", dir.display()));
            });
        }
        out.send(&store, C, "Read the Skill Library Again", AppCommand::RescanSkills).alias("Rescan Skills");

        // What is listed on Discover now.
        let listed: Vec<SkillListing> = match (&page.browsing, &page.search, &page.local) {
            (Some(c), ..) => match page.repos.get(c.repo) {
                Some(Load::Ready(l)) => l.clone(),
                _ => vec![],
            },
            (None, Load::Ready(l), _) if !page.query.is_empty() => l.clone(),
            (.., Load::Ready(l)) => l.clone(),
            _ => vec![],
        };
        let listed: Vec<SkillListing> = listed.into_iter().filter(|l| !s.installing(&l.source)).collect();
        if page.tab == Tab::Discover && !listed.is_empty() {
            let store = store.clone();
            out.pick(C, "Install a Listed Skill…", "Which skill", move |out, _, _| {
                for l in listed.iter().take(MAX_ROWS) {
                    out.send(&store, "", l.name.clone(), AppCommand::InstallSkills { source: l.source.clone() }).detail(l.origin.clone()).about(l.description.clone().unwrap_or_default());
                }
            });
        }

        // The installed ones.
        if s.skills.is_empty() {
            return;
        }
        for k in &s.skills {
            let name = k.name.clone();
            out.send(&store, C, format!("{} /{}", if k.enabled { "Turn Off" } else { "Turn On" }, k.name), AppCommand::SetSkillEnabled { name, enabled: !k.enabled })
                .id(format!("skills.enable.{}", k.name))
                .alias(format!("{} Skill {}", if k.enabled { "Disable" } else { "Enable" }, k.name))
                .about(k.description.clone());
        }
        let updatable: Vec<Skill> = s.skills.iter().filter(|k| k.source.as_ref().is_some_and(|src| !s.skills_installing.contains(src))).cloned().collect();
        if !updatable.is_empty() {
            let (st, list) = (store.clone(), updatable.clone());
            out.add(C, "Update All Skills", move |window, cx| {
                for k in &list {
                    let command = AppCommand::UpdateSkill { name: k.name.clone() };
                    st.update(cx, |s, cx| {
                        s.dispatch(command, window, cx);
                    });
                }
            });
            let (st, list) = (store.clone(), updatable);
            out.pick(C, "Update a Skill…", "Which skill to update", move |out, _, _| {
                for k in &list {
                    out.send(&st, "", k.name.clone(), AppCommand::UpdateSkill { name: k.name.clone() }).detail(k.description.clone());
                }
            });
        }
        let (st, all) = (store.clone(), s.skills.clone());
        out.pick(C, "Remove a Skill…", "Which skill to remove", move |out, _, _| {
            for k in &all {
                out.send(&st, "", k.name.clone(), AppCommand::RemoveSkill { name: k.name.clone() }).detail(k.description.clone());
            }
        })
        .alias("Uninstall Skill");
        let pages: Vec<(String, String)> = s.skills.iter().filter_map(|k| Some((k.name.clone(), k.source.as_ref().and_then(SkillSource::web_url)?))).collect();
        if !pages.is_empty() {
            out.pick(C, "Open a Skill's Source Page…", "Which skill", move |out, _, _| {
                for (name, url) in &pages {
                    out.link("", name.clone(), url.clone()).detail(url.clone());
                }
            });
        }
        if local {
            let dirs: Vec<(String, std::path::PathBuf)> = s.skills.iter().map(|k| (k.name.clone(), k.dir.clone())).collect();
            out.pick(C, "Open a Skill's Folder…", "Which skill", move |out, _, _| {
                for (name, dir) in &dirs {
                    let url = format!("file://{}", dir.display());
                    out.link("", name.clone(), url).detail(tildify(dir));
                }
            });
        }
    }
}
