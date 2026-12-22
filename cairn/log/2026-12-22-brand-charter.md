---
cairn: log
change: brand-charter
date: 2026-12-22
---

# The app follows the brand charter

The boards approved by the owner on 2026-12-22 carried to the code, over the colours of cairn/changes/brand-palette. Spec: "The app draws in its own palette", "Titles are set in the brand's face" and "A save names itself" added to cairn/spec/offline-store.md, the row marks, the selection and the open tab moved in offline-store.md, mail.md, calendar.md and tasks.md. The change stays active for the owner's device check.

## What landed

- Colours: one token per role in values/colors.xml and values-night/colors.xml. `colorAccent` is the mark tone, a fill names `accent` under `on_accent`, a word `accent_ink`, a pick `selection`; brick and green take their washes. The WCAG switch of `Host.accentContrast` is gone, both accents being light.
- Type: Bricolage Grotesque as a static instance at weight 450, its SIL Open Font License in the APK under assets/licenses; `Title` styles for layouts, `ui/Faces` for what is drawn in code. Section headings lose their capitals.
- Shapes: white cards with a hairline, radii 16, 12 and 8 from dimens.xml, switches, dialogs, pickers and menus of the app's own, no tinted top band, the reader and the composer on white.
- Rows: the unread dot in the gutter, a picked row grey under an ink disc, a row stepping back by its tones instead of half strength.
- The editors' floating button says Save.
- Logo: the calmer gradient in logo.svg, the launcher icon, the bar icon and the Capture shortcut. The app has no adaptive release icon, monochrome layer, splash of its own or notification colour, so none was changed.

Checked on the JVM: build, unit tests, and the main screens drawn by Robolectric in both themes and compared with the boards. Lint reports 24 errors, the same ones before and after.

## Left

The device check, and new captures in screenshots/: they still show the former palette.
