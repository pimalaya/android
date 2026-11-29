---
cairn: delta
id: main-tab-drawer-swipe
---

# Main-tab drawer swipe

## ADDED Requirements

### Requirement: Main-tab swipes distinguish drawer opening from vertical scrolling

The Mail, Contacts, Calendar, Tasks and Files main tabs SHALL allow opening the accounts drawer with a rightward swipe beginning in their content, including when their lists are empty. The drawer SHALL track horizontal finger movement and settle open or closed on release according to distance and velocity, using the existing drawer appearance and accessibility behavior. The gesture SHALL exceed the platform touch threshold and be predominantly horizontal before the drawer takes it. Vertical scrolling and pull-to-refresh SHALL NOT open the drawer. Once a gesture is assigned to vertical scrolling, later lateral movement in the same gesture SHALL NOT open the drawer. A gesture claimed for drawer opening SHALL cancel the child gesture and SHALL NOT also scroll, refresh or activate a row. Taps, small jitter, cancelled gestures and multi-touch SHALL NOT trigger full-content drawer opening. This new gesture SHALL NOT apply to detail pages, editors, settings or onboarding. The burger and existing accessible drawer controls SHALL remain available.

#### Scenario: Opening from every main tab
- GIVEN any of the five main tabs with the drawer closed
- WHEN the user makes a deliberate rightward swipe in its content
- THEN the accounts drawer opens without activating the touched content

#### Scenario: Vertical scrolling stays vertical
- GIVEN a main tab with the drawer closed
- WHEN the user scrolls vertically or pulls to refresh with incidental lateral motion
- THEN the original vertical action remains available and the drawer stays closed

#### Scenario: A horizontal swipe is not a pull-to-refresh
- GIVEN a main tab at the top of its list
- WHEN a horizontal rightward swipe is accepted for drawer opening
- THEN the drawer opens and that gesture neither scrolls the list nor requests a refresh

#### Scenario: Other screens retain their gestures
- GIVEN an editor, detail page, settings or onboarding screen
- WHEN the user swipes within its content
- THEN the new full-content drawer gesture does not take that input

## MODIFIED Requirements

None.

## REMOVED Requirements

None.
