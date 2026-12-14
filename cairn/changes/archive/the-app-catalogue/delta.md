---
cairn: delta
change: the-app-catalogue
---

# Delta: the bridge on io-free's app catalogue

Capability file: cairn/spec/network-trust.md.

## ADDED Requirements

### Requirement: A Basic login holding a colon is refused
The bridge SHALL refuse to build an HTTP Basic credential whose login holds a colon, before any request: RFC 7617 section 2 ends the user-id at the first colon, so the server would read another user.

#### Scenario: A login with a colon
- GIVEN a CardDAV account whose login is `jane:work`
- WHEN it signs in
- THEN nothing is sent, and the failure says the username holds a colon

## MODIFIED Requirements

## REMOVED Requirements
