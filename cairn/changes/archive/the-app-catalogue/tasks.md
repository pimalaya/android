---
cairn: tasks
change: the-app-catalogue
---

# Tasks

- [x] `app!` with the net, tag and body modules; `Client::app`
- [x] Net module over the transport, `NetUrlOpen`, the resolver's TCP connect
- [x] HTTP and discovery as layers on the `App`, no pump of their own on the network
- [x] IMAP on `ImapRun` and `ImapBodyRun`, bodies through io-imap's body module
- [x] SMTP on `SmtpRun`, STARTTLS through the TLS upgrade
- [x] Follow the libraries' API changes (one IMAP command error, io-smtp's module paths, io-free's net params, fallible Basic credentials)
- [x] Tests on the `App` (771 passed, 1 ignored; 770 before); clippy, rustdoc, `cargo ndk -t arm64-v8a check`
- [x] Spec folded, log written, CHANGELOG
