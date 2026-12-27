# Fonts

- `Geist-*.ttf`, `GeistMono-*.ttf`: the app's own type, SIL OFL (`OFL.txt`).
- `JetBrainsMono-400.ttf` (SIL OFL, `OFL-JetBrainsMono.txt`) and `SymbolsNerdFontMono.ttf` (Nerd Fonts,
  MIT, `LICENSE-NerdFonts.txt`): what a terminal draws beyond Geist Mono. Only phones and browsers
  get them; on a desktop these characters come from the user's own fonts.

The symbols font has one change: `m` is mapped to its empty glyph. GPUI skips a font without an
`m`, taking it for a broken one.
