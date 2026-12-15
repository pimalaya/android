---
cairn: log
change: bottom-navigation-pill-ripple
landed: 2026-11-29
---

# Bottom navigation ripple follows the indicator

All five bottom navigation items now draw the platform ripple as a foreground on their indicator frame, masked to the same pill shape as the selected background. The frame duplicates its parent's drawable state, so pressing the label or focusing the whole item still activates feedback within the pill. The full item remains clickable and focusable; selection backgrounds, labels, badges, theme colors and navigation callbacks are unchanged.

This is a trivial XML styling fix, with no separate proposal, Java changes or new dependencies.

Validation: Android Studio found no errors in either edited XML resource, with existing layout warnings. The Windows wrapper command `gw ./android/gradlew.bat -p android :app:assembleDebug --console=plain` passed after the Windows AAPT2 checksum fix recorded separately. Unit tests were not run: this environment has no Nix devshell providing the required host SQLite library. The ripple animation has not been checked on a device.

Capabilities moved: offline-store. CHANGELOG.md records the visible fix.
