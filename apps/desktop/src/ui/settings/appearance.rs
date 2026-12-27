//! Settings → Appearance: theme, accent and tone, interface size, and where things sit.

use super::*;
use crate::ui::theme::apply_preference;
use gpui_kit::component::{Sizable as _, input::Input};

impl SettingsView {
    pub(super) fn edit_appearance(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Appearance)) {
        crate::ui::theme::edit_appearance(&self.store, f, cx);
        cx.notify();
    }

    pub(super) fn render_appearance(&mut self, s: &Settings, cx: &mut Context<Self>) -> AnyElement {
        let pal = tokens::p(cx);
        let a = s.appearance.clone();

        let mut themes = h_flex().gap(sz(12.)).flex_wrap();
        for (pref, label) in [(ThemePreference::System, "System"), (ThemePreference::Light, "Light"), (ThemePreference::Dark, "Dark")] {
            let selected = s.theme == pref;
            themes = themes.child(
                v_flex()
                    .id(label)
                    .gap_2()
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.update(cx, |s| s.theme = pref);
                        apply_preference(pref, window, cx);
                    }))
                    .child(
                        div()
                            .p(sz(3.))
                            .rounded(sz(tokens::radius::LG + 3.))
                            .border_2()
                            .border_color(if selected { pal.brand } else { gpui_kit::transparent_black() })
                            .child(match pref {
                                ThemePreference::System => h_flex()
                                    .rounded(sz(tokens::radius::LG))
                                    .overflow_hidden()
                                    .child(theme_preview(&tokens::Palette::themed(false, &s.appearance), 76.))
                                    .child(theme_preview(&tokens::Palette::themed(true, &s.appearance), 76.))
                                    .into_any_element(),
                                ThemePreference::Light => div().rounded(sz(tokens::radius::LG)).overflow_hidden().child(theme_preview(&tokens::Palette::themed(false, &s.appearance), 152.)).into_any_element(),
                                ThemePreference::Dark => div().rounded(sz(tokens::radius::LG)).overflow_hidden().child(theme_preview(&tokens::Palette::themed(true, &s.appearance), 152.)).into_any_element(),
                            }),
                    )
                    .child(
                        h_flex()
                            .gap(sz(6.))
                            .items_center()
                            .justify_center()
                            .text_size(sz(tokens::text::SM))
                            .text_color(if selected { pal.text } else { pal.text_muted })
                            .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(label),
                    ),
            );
        }

        let mut sizes = segment_track(&pal);
        for (scale, label) in [(1.0f32, "Compact"), (1.15, "Default"), (1.3, "Large"), (1.45, "Larger")] {
            sizes = sizes.child(segment(SharedString::from(format!("scale-{label}")), label, (s.ui_scale - scale).abs() < 0.01, &pal).on_click(cx.listener(move |this, _, window, cx| {
                this.update(cx, |s| s.ui_scale = scale);
                tokens::set_scale(scale);
                crate::ui::theme::tune(cx);
                window.refresh();
            })));
        }

        let mut accents = h_flex().gap(sz(10.)).items_center().flex_wrap();
        for preset in Accent::PRESETS {
            let color = hex(preset.hex(pal.dark).unwrap_or(0x8B7CF6));
            let selected = a.accent == preset;
            accents = accents.child(
                div()
                    .id(SharedString::from(format!("accent-{}", preset.label())))
                    .p(sz(2.))
                    .rounded_full()
                    .border_2()
                    .border_color(if selected { color } else { gpui_kit::transparent_black() })
                    .cursor_pointer()
                    .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(preset.label()).build(window, cx))
                    .on_click(cx.listener(move |this, _, _, cx| this.edit_appearance(cx, |a| a.accent = preset)))
                    .child(div().size(sz(22.)).rounded_full().bg(color).border_1().border_color(pal.border_strong)),
            );
        }
        let custom = a.accent == Accent::Custom;
        let custom_color = hex(a.accent_hex(pal.dark));
        accents = accents.child(
            h_flex()
                .gap(sz(8.))
                .items_center()
                .pl(sz(6.))
                .child(
                    div()
                        .id("accent-custom")
                        .p(sz(2.))
                        .rounded_full()
                        .border_2()
                        .border_color(if custom { custom_color } else { gpui_kit::transparent_black() })
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            let ok = this.settings(cx).appearance.custom_accent.as_deref().and_then(parse_hex_color).is_some();
                            if ok {
                                this.edit_appearance(cx, |a| a.accent = Accent::Custom);
                            }
                        }))
                        .child(
                            div()
                                .size(sz(22.))
                                .rounded_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .bg(if custom { custom_color } else { pal.surface_hover })
                                .border_1()
                                .border_color(pal.border_strong)
                                .child(icon("pipette").size(sz(12.)).text_color(if custom { pal.on_brand } else { pal.text_muted })),
                        ),
                )
                .child(div().w(sz(110.)).child(Input::new(&self.accent_input).small())),
        );

        let mut tones = h_flex().gap(sz(12.)).flex_wrap();
        for tone in Tone::ALL {
            let selected = a.tone == tone;
            let mut look = a.clone();
            look.tone = tone;
            let preview = tokens::Palette::themed(pal.dark, &look);
            tones = tones.child(
                v_flex()
                    .id(SharedString::from(format!("tone-{}", tone.label())))
                    .gap(sz(6.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| this.edit_appearance(cx, |a| a.tone = tone)))
                    .child(
                        div()
                            .p(sz(3.))
                            .rounded(sz(tokens::radius::MD + 3.))
                            .border_2()
                            .border_color(if selected { pal.brand } else { gpui_kit::transparent_black() })
                            .child(
                                h_flex()
                                    .w(sz(84.))
                                    .h(sz(44.))
                                    .rounded(sz(tokens::radius::MD))
                                    .overflow_hidden()
                                    .border_1()
                                    .border_color(preview.border)
                                    .child(div().w(sz(22.)).h_full().bg(preview.chrome).border_r_1().border_color(preview.border))
                                    .child(
                                        v_flex()
                                            .flex_1()
                                            .h_full()
                                            .bg(preview.bg)
                                            .p(sz(6.))
                                            .gap(sz(4.))
                                            .child(div().h(sz(8.)).w(sz(30.)).rounded(sz(3.)).bg(preview.surface_hover))
                                            .child(div().h(sz(8.)).w(sz(20.)).rounded(sz(3.)).bg(preview.brand)),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .text_size(sz(tokens::text::SM))
                            .text_color(if selected { pal.text } else { pal.text_muted })
                            .when(selected, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(tone.label()),
                    ),
            );
        }

        let side = |label: &'static str, active: bool, set: Side, cx: &mut Context<Self>| {
            segment(SharedString::from(format!("side-{label}")), label, active, &pal)
                .on_click(cx.listener(move |this, _, _, cx| this.edit_appearance(cx, |a| a.sidebar_side = set)))
        };
        let sides = segment_track(&pal)
            .child(side("Left", a.sidebar_side == Side::Left, Side::Left, cx))
            .child(side("Right", a.sidebar_side == Side::Right, Side::Right, cx));
        let mut docks = segment_track(&pal);
        for d in Dock::ALL {
            docks = docks.child(
                segment(SharedString::from(format!("dock-{}", d.label())), d.label(), a.terminal_dock == d, &pal)
                    .on_click(cx.listener(move |this, _, _, cx| this.edit_appearance(cx, |a| a.terminal_dock = d))),
            );
        }

        groups()
            .child(group(
                "Theme",
                "",
                rows(
                    [
                        wide_row("Mode", "System follows your computer’s light or dark mode", themes, cx),
                        wide_row("Accent", "Marks what’s live and selected. Pick one, or type any color", accents, cx),
                        wide_row("Tone", "The tint of the surfaces", tones, cx),
                    ],
                    cx,
                ),
                cx,
            ))
            .child(group(
                "Layout",
                "",
                rows(
                    [
                        row("Interface size", "Text, buttons and spacing grow together", sizes, cx),
                        row("Sidebar", "The side of the window it sits on", sides, cx),
                        row("Terminal", "Where a chat’s terminal opens", docks, cx),
                    ],
                    cx,
                ),
                cx,
            ))
            .into_any_element()
    }
}

/// A miniature of the workspace in a given palette (sidebar, bubble, composer).
fn theme_preview(pal: &tokens::Palette, w: f32) -> impl IntoElement {
    let h = 96.;
    h_flex()
        .w(sz(w))
        .h(sz(h))
        .bg(pal.bg)
        .overflow_hidden()
        .child(
            v_flex()
                .w(sz(38.))
                .flex_none()
                .h_full()
                .bg(pal.chrome)
                .border_r_1()
                .border_color(pal.border)
                .p(sz(6.))
                .gap(sz(5.))
                .child(div().h(sz(8.)).rounded(sz(3.)).bg(pal.brand))
                .child(div().h(sz(5.)).w(sz(22.)).rounded(sz(2.)).bg(pal.surface_hover))
                .child(div().h(sz(5.)).w(sz(18.)).rounded(sz(2.)).bg(pal.surface_hover))
                .child(div().h(sz(5.)).w(sz(24.)).rounded(sz(2.)).bg(pal.surface_hover)),
        )
        .child(
            v_flex()
                .flex_1()
                .p(sz(8.))
                .gap(sz(6.))
                .child(h_flex().justify_end().child(div().h(sz(10.)).w(sz(48.)).rounded(sz(5.)).bg(pal.surface_hover)))
                .child(div().h(sz(4.)).w(relative(0.9)).rounded(sz(2.)).bg(pal.text_faint))
                .child(div().h(sz(4.)).w(relative(0.7)).rounded(sz(2.)).bg(pal.text_faint))
                .child(div().flex_1())
                .child(
                    h_flex()
                        .h(sz(18.))
                        .px(sz(5.))
                        .rounded(sz(5.))
                        .border_1()
                        .border_color(pal.border_strong)
                        .bg(pal.surface)
                        .justify_end()
                        .items_center()
                        .child(div().size(sz(9.)).rounded(sz(3.)).bg(pal.brand)),
                ),
        )
}
