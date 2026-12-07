# total-recall icon

The project icon: a head profile with a CPU chip — the agent's mind as
silicon, drawn bold enough to survive a 16 px taskbar glyph.

## Origin

- Source: [Artificial Intelligence by Salman Azzumardi, Noun Project
  #8079168](https://thenounproject.com/icon/artificial-intelligence-8079168/)
- Licence: **Royalty-Free**, purchased 7 Dec 2026 — paid licence, no
  attribution required by the licence terms. This README records the
  provenance anyway.

## Files

- `noun_ArtificialIntelligence_8079168.svg` — the purchased vector (1200 pt
  viewBox, single path, black on transparent). Source of truth for every
  derived form: the site banner, the favicon and the installer icon.
- `noun_ArtificialIntelligence_8079168_@1200.png` — the 1200×1200 PNG render
  from the purchase.

Licensing and provenance: see [LICENCE.md](LICENCE.md) in this folder.

## Derived forms (elsewhere in the repo)

- Site banner: the docs site draws `icon.svg` beside the "total-recall"
  wordmark; under the dark themes the banner is colour-inverted, the same
  trick `git-veil`'s `docs/site.css` ships.
- Favicon: `docs/src/favicon.svg` + `favicon.png` (mdBook serves them from
  the source root).
- Installer: the windows build packs a multi-size `.ico` (256/48/32/16)
  from a simplified small-form edit of `icon.svg` — interior detail thins
  out at 16 px, so the small form drops the chip pins and thickens the
  outline.
