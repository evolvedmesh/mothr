//! Updating the app itself, where no store does it (Android). A newer release is offered above
//! the chats and in the settings; with "Download updates" on it is fetched before it is offered.

use crate::platform::{Update, platform};
use crate::prefs;
use crate::ui::*;
use chrono::{DateTime, TimeDelta, Utc};
use gpui_kit::component::{button::{Button, ButtonVariants as _}, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use mothr_ui::kit::*;
use mothr_ui::tokens::{self, Palette, sz};
use std::time::Duration;

/// Starting the app is busy enough without it.
const FIRST_LOOK: Duration = Duration::from_secs(5);
/// How often to see whether a look is due, and how long one is good for. The clock on the wall
/// counts, not the timer: a phone asleep stops timers.
const TICK: Duration = Duration::from_secs(15 * 60);
const GOOD_FOR: TimeDelta = TimeDelta::hours(12);

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    /// Not looked yet, or the last look by itself didn't work out.
    Unknown,
    Looking,
    Latest,
    Available(Update),
    Downloading(Update),
    /// Downloaded and checked.
    Ready(Update),
    /// The system's installer has it.
    Installing(Update),
    /// With the update it was about, if it got that far.
    Failed(String, Option<Update>),
}

impl State {
    fn busy(&self) -> bool {
        matches!(self, Self::Looking | Self::Downloading(_) | Self::Installing(_))
    }

    fn found(answer: Option<Update>) -> Self {
        match answer {
            Some(u) if u.downloaded => Self::Ready(u),
            Some(u) => Self::Available(u),
            None => Self::Latest,
        }
    }

    /// The line above the chats, while there is something to do about an update.
    fn headline(&self) -> Option<String> {
        Some(match self {
            Self::Available(u) => format!("Mothr {} is available", u.version),
            Self::Downloading(u) => format!("Downloading Mothr {}…", u.version),
            Self::Ready(u) => format!("Mothr {} is ready to install", u.version),
            Self::Installing(u) => format!("Installing Mothr {}…", u.version),
            Self::Failed(why, Some(_)) => format!("Couldn't update: {why}"),
            _ => return None,
        })
    }

    fn action(&self) -> Option<&'static str> {
        Some(match self {
            Self::Unknown | Self::Latest => "Check",
            Self::Available(_) => "Update",
            Self::Ready(_) => "Install",
            Self::Failed(..) => "Try again",
            _ => return None,
        })
    }
}

/// What a look for a new release is for.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    /// By itself: keeps quiet when it fails.
    Routine,
    /// The user wants to know.
    Asked,
    /// The user wants it installed.
    Install,
}

pub struct Updates {
    pub state: State,
    looked: Option<DateTime<Utc>>,
    /// The latest step: what an earlier one still says is old news.
    step: usize,
    _routine: Task<()>,
}

struct Shared(Entity<Updates>);
impl Global for Shared {}

/// Start looking for updates now and then.
pub fn start(cx: &mut App) {
    let updates = cx.new(|cx| Updates {
        state: State::Unknown,
        looked: None,
        step: 0,
        _routine: cx.spawn(async move |this: WeakEntity<Updates>, cx| {
            cx.background_executor().timer(FIRST_LOOK).await;
            while this.update(cx, |u, cx| u.look_if_due(cx)).is_ok() {
                cx.background_executor().timer(TICK).await;
            }
        }),
    });
    cx.set_global(Shared(updates));
}

pub fn updates(cx: &App) -> Entity<Updates> {
    cx.global::<Shared>().0.clone()
}

impl Updates {
    /// The app is on screen again.
    pub fn resumed(&mut self, cx: &mut Context<Self>) {
        // The installer's question was left without an answer: let it be asked again.
        if let State::Installing(u) = &self.state {
            self.state = State::Ready(u.clone());
            cx.notify();
        }
        if self.looked.is_some() {
            self.look_if_due(cx);
        }
    }

    fn look_if_due(&mut self, cx: &mut Context<Self>) {
        let due = self.looked.is_none_or(|at| Utc::now() - at >= GOOD_FOR);
        if due && !self.state.busy() && !matches!(self.state, State::Ready(_)) {
            self.look(Look::Routine, cx);
        }
    }

    fn look(&mut self, why: Look, cx: &mut Context<Self>) {
        let Some(answer) = platform(cx).check_update() else { return };
        let before = std::mem::replace(&mut self.state, State::Looking);
        self.then(answer, cx, move |this, answer, cx| {
            match answer {
                Some(Ok(found)) => {
                    this.looked = Some(Utc::now());
                    this.state = State::found(found);
                }
                // Offline, say. It is tried again at the next tick.
                _ if why == Look::Routine => this.state = before,
                Some(Err(e)) => this.state = State::Failed(e, None),
                None => this.state = State::Unknown,
            }
            match &this.state {
                State::Available(u) if why == Look::Install || prefs::prefs(cx).auto_update => this.download(u.clone(), why == Look::Install, cx),
                State::Ready(u) if why == Look::Install => this.install(u.clone(), cx),
                _ => {}
            }
        });
    }

    fn download(&mut self, update: Update, install: bool, cx: &mut Context<Self>) {
        let answer = platform(cx).download_update(&update);
        self.state = State::Downloading(update.clone());
        self.then(answer, cx, move |this, answer, cx| match answer {
            Some(Ok(())) => {
                this.state = State::Ready(update.clone());
                if install {
                    this.install(update, cx);
                }
            }
            Some(Err(e)) => this.state = State::Failed(e, Some(update)),
            None => this.state = State::Available(update),
        });
    }

    fn install(&mut self, update: Update, cx: &mut Context<Self>) {
        let answer = platform(cx).install_update(&update);
        self.state = State::Installing(update.clone());
        self.then(answer, cx, move |this, answer, _| {
            this.state = match answer {
                Some(Err(e)) => State::Failed(e, Some(update)),
                // Installed, the system replaces the app. Turned down, it can be asked for again.
                _ => State::Ready(update),
            };
        });
    }

    fn then<T: 'static>(&mut self, answer: crate::platform::Reply<T>, cx: &mut Context<Self>, f: impl FnOnce(&mut Self, Option<T>, &mut Context<Self>) + 'static) {
        self.step += 1;
        let step = self.step;
        cx.spawn(async move |this, cx| {
            let answer = answer.await.ok();
            let _ = this.update(cx, |this, cx| {
                if this.step == step {
                    f(this, answer, cx);
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// The button beside the update: do what comes next.
    pub fn go(&mut self, cx: &mut Context<Self>) {
        match self.state.clone() {
            State::Available(u) => self.download(u, true, cx),
            State::Ready(u) => self.install(u, cx),
            // Looked for anew: a newer one may be out by now.
            State::Failed(_, Some(_)) => self.look(Look::Install, cx),
            s if !s.busy() => self.look(Look::Asked, cx),
            _ => {}
        }
    }

    /// Whether new releases are downloaded before the user asks for them.
    pub fn set_automatic(&mut self, on: bool, cx: &mut Context<Self>) {
        prefs::update(cx, |p| p.auto_update = on);
        if let State::Available(u) = &self.state
            && on
        {
            self.download(u.clone(), false, cx);
        }
    }

    fn button(&self, id: &'static str) -> Option<Button> {
        let label = self.state.action()?;
        let b = Button::new(id).tappable().label(label).on_click(|_, _, cx| updates(cx).update(cx, |u, cx| u.go(cx)));
        Some(if matches!(self.state, State::Available(_) | State::Ready(_)) { b.primary() } else { b.outline() })
    }
}

/// Above the chats, when there is an update to do something about.
pub fn banner(cx: &App) -> Option<AnyElement> {
    let shared = updates(cx);
    let u = shared.read(cx);
    let pal = tokens::p(cx);
    let line = u.state.headline()?;
    let failed = matches!(u.state, State::Failed(..));
    let tint = if failed { pal.warning } else { pal.brand };
    let notes = match &u.state {
        State::Available(u) | State::Ready(u) => Some(u.notes.clone()).filter(|n| !n.is_empty()),
        _ => None,
    };
    let text = v_flex().id("update-notes").flex_1().min_w_0().child(div().text_size(sz(tokens::text::BASE)).child(line));
    Some(
        h_flex()
            .flex_none()
            .mx(sz(12.))
            .mb(sz(8.))
            .pl(sz(14.))
            .pr(sz(8.))
            .py(sz(8.))
            .min_h(sz(56.))
            .gap(sz(12.))
            .items_center()
            .rounded(sz(tokens::radius::LG))
            .border_1()
            .border_color(tint.opacity(0.35))
            .bg(tint.opacity(0.06))
            .child(icon(if failed { "triangle-alert" } else { "download" }).flex_none().size(sz(18.)).text_color(tint))
            .child(match notes {
                Some(url) => text
                    .cursor_pointer()
                    .child(div().text_size(sz(tokens::text::SM)).text_color(pal.text_muted).child("See what's new"))
                    .on_click(move |_, _, cx| platform(cx).open_url(&url, cx)),
                None => text,
            })
            .children(u.button("update-banner"))
            .into_any_element(),
    )
}

/// The app's version in the settings, and where updating it stands.
pub fn version_row(pal: &Palette, cx: &App) -> AnyElement {
    let shared = updates(cx);
    let u = shared.read(cx);
    let sub = match &u.state {
        State::Unknown => None,
        State::Looking => Some("Checking for an update…".to_string()),
        State::Latest => Some("Up to date".into()),
        State::Available(u) => Some(format!("{} is available · {:.0} MB", u.version, u.size as f64 / 1_048_576.)),
        State::Failed(why, _) => Some(why.clone()),
        s => s.headline(),
    };
    row("version", Some("smartphone"), format!("Mothr {}", platform(cx).version()), sub, pal).when_some(u.button("update"), |d, b| d.child(b)).into_any_element()
}

#[cfg(test)]
mod tests {
    // Not `*`: GPUI has a `test` of its own.
    use super::{State, Update};

    fn update(downloaded: bool) -> Update {
        Update { version: "0.7.0".into(), notes: String::new(), size: 1, downloaded }
    }

    #[test]
    fn a_release_that_is_here_already_only_needs_installing() {
        assert_eq!(State::found(Some(update(true))).action(), Some("Install"));
        assert_eq!(State::found(Some(update(false))).action(), Some("Update"));
        assert_eq!(State::found(None), State::Latest);
    }

    #[test]
    fn the_banner_shows_only_with_an_update_to_act_on() {
        for quiet in [State::Unknown, State::Looking, State::Latest, State::Failed("offline".into(), None)] {
            assert_eq!(quiet.headline(), None, "{quiet:?}");
        }
        for said in [State::Available(update(false)), State::Ready(update(true)), State::Failed("offline".into(), Some(update(false)))] {
            assert!(said.headline().is_some() && said.action().is_some(), "{said:?}");
        }
    }
}
