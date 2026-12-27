//! App assets: gpui-kit's catalog (Lucide icons and component art) plus Mothr's own files.

use gpui_kit::{AssetSource, Result, SharedString};
use std::borrow::Cow;

/// Agent logos (see assets/logos/NOTICE.md), served at `logos/<agent id>.svg`.
const LOGOS: &[(&str, &[u8])] = &[
    ("logos/claude_code.svg", include_bytes!("../assets/logos/claude_code.svg")),
    ("logos/codex.svg", include_bytes!("../assets/logos/codex.svg")),
    ("logos/copilot.svg", include_bytes!("../assets/logos/copilot.svg")),
    ("logos/open_code.svg", include_bytes!("../assets/logos/open_code.svg")),
    ("logos/hermes.svg", include_bytes!("../assets/logos/hermes.svg")),
];

/// Mothr's own mark: the app icon (the one the macOS and Linux packages ship), served at `mothr.svg`.
const MARK: (&str, &[u8]) = ("mothr.svg", include_bytes!("../../../apps/desktop/macos/icon.svg"));

#[cfg(not(any(target_family = "wasm", target_os = "android", target_os = "ios")))]
use gpui_kit::assets::AllAssets as Icons;
#[cfg(any(target_family = "wasm", target_os = "android", target_os = "ios"))]
use super::web_icons::WebIcons as Icons;

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = LOGOS.iter().chain([&MARK]).find(|(p, _)| *p == path) {
            return Ok(Some(Cow::Borrowed(bytes)));
        }
        Icons.load(path)
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        let mut out = Icons.list(path)?;
        out.extend(LOGOS.iter().chain([&MARK]).filter(|(p, _)| p.starts_with(path)).map(|(p, _)| SharedString::from(*p)));
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::web_icons::WebIcons;
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::AllAssets;
    use std::collections::BTreeSet;
    use std::path::Path;

    /// The icons named in the sources the web and phone apps are built from, and the components' own.
    fn used() -> BTreeSet<String> {
        fn scan(dir: &Path, names: &mut BTreeSet<String>) {
            for entry in std::fs::read_dir(dir).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() {
                    scan(&path, names);
                } else if path.extension().is_some_and(|e| e == "rs") && !path.ends_with("web_icons.rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    names.extend(text.split('"').filter(|s| !s.is_empty() && s.len() < 40 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')).map(str::to_string));
                }
            }
        }
        let mut names = BTreeSet::new();
        for from in ["../mothr-ui/src", "../mothr-pocket/src", "../mothr-core/src"] {
            scan(&Path::new(env!("CARGO_MANIFEST_DIR")).join(from), &mut names);
        }
        let known = |n: &String| AllAssets.load(&format!("icons/{n}.svg")).is_ok_and(|i| i.is_some());
        let own = gpui_kit::assets::Assets.list("icons/").unwrap().into_iter().filter_map(|p| Some(p.strip_prefix("icons/")?.strip_suffix(".svg")?.to_string()));
        names.into_iter().filter(known).chain(own).collect()
    }

    #[test]
    fn web_and_phone_have_the_icons_they_draw() {
        let used = used();
        if std::env::var_os("MOTHR_UPDATE_ICONS").is_some() {
            let ident = |n: &str| n.split('-').map(|w| w[..1].to_uppercase() + &w[1..]).collect::<String>();
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/web_icons.rs");
            let old = std::fs::read_to_string(&path).unwrap();
            let head = &old[..old.find("gpui_kit::assets").unwrap()];
            let list: String = used.iter().map(|n| format!("    {},\n", ident(n))).collect();
            std::fs::write(path, format!("{head}gpui_kit::assets::icon_assets!(pub WebIcons, [\n{list}]);\n")).unwrap();
            return;
        }
        let missing: Vec<_> = used.iter().filter(|n| WebIcons.load(&format!("icons/{n}.svg")).unwrap().is_none()).collect();
        assert!(missing.is_empty(), "run MOTHR_UPDATE_ICONS=1 cargo test -p mothr-ui icons: {missing:?}");
    }
}
