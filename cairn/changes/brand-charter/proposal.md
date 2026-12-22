---
cairn: change
id: brand-charter
status: active
created: 2026-12-22
---

# The brand charter

## Why

The palette of cairn/changes/brand-palette put a saturated magenta on every action, tick, link and dot, under white text by day and plum by night, on tinted cards. The owner approved a charter shared by the website, the blog and the apps, and its boards for this app, light and dark, on 2026-12-22.

## What

One token per role. The accent itself becomes a fill alone, light in both themes and always under the same deep plum:

| Token | Light | Dark | For |
|-------|-------|------|-----|
| accent | `#FAB8CC` | `#F8B5C9` | fills: the main action, a switch on, today, a count |
| on accent | `#581D34` | `#49172A` | text and glyphs on the accent, never white |
| accent mark | `#D45687` | `#F293B2` | small signs and lines: the unread dot, focus, progress, the open tab's icon |
| accent ink | `#923258` | `#F8C6D5` | words one can press |
| selection | `#291E22` at 8% | `#F1E9EC` at 8% | what is picked: a grey, under an ink disc and a check |
| error, error wash | `#A43522`, `#FFE9E4` | `#F59D8B`, `#4C221B` | brick: failures and removals |
| ok, ok wash | `#256041`, `#DAF7E5` | `#91D6AE`, `#183525` | green: synced and done |
| star, star line | `#F2BE3C`, `#956A14` | `#F2BE3C` for both | the star and its ochre edge by day |
| page, surface, sunken | `#FCF7F9`, `#FFFFFF`, `#FEFBFC` | `#150F12`, `#20181C`, `#1B1417` | the paper page, a card, what sits inside a card |
| ink, ink secondary | `#291E22`, `#6B5B62` | `#F1E9EC`, `#B8A7AE` | text |

- The platform's `colorAccent` is the mark tone, since the framework draws lines and small signs with it; a fill names `accent` and a word `accent_ink`.
- Titles in Bricolage Grotesque at weight 450, bundled as a static instance (weight 450, width 100, optical size 24) made with fonttools from the variable file of google/fonts, so the weight depends on no axis support of the platform. Its licence, the SIL Open Font License 1.1, ships in the APK under assets/licenses.
- White cards with a hairline on a paper page, radii of 16 for cards, 12 for controls and 8 for tags; no tinted top band; the unread dot in the gutter; a page where a message is read or written white whole.
- The editors' floating button names itself: Save.
- A dialog's positive action is filled, but for a notice whose one button only closes it.
- The logo keeps its shape and takes a calmer gradient: `#DC6694`, `#C9517F` at 59%, `#B3406E`.
- What is past, closed or not downloaded steps back by the secondary tone and an avatar at 70%, where the whole row was drawn at half strength.

It replaces the colours of cairn/changes/brand-palette, whose serif titles are dropped with it.
