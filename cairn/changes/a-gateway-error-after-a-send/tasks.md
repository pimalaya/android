---
cairn: tasks
change: a-gateway-error-after-a-send
---

- [ ] Graph `sendMail` answered 503 and 502 parks the row unconfirmed, the next drain sending nothing (check: test through `Client` over `FakeServer`, seen failing with `uncertain` reading `taken` alone)
- [ ] Gmail `messages.send` answered 500 parks the row unconfirmed (check: as above, and failing with `http_status` missing the Gmail arm)
- [ ] A 429 with `Retry-After` on a send keeps the row pending (check: test)
- [ ] `send_taken` docs in rust/src/mail/msgraph.rs and rust/src/mail/gmail.rs name where the 5xx rule lives (check: read)
- [ ] Gate: `cargo test --locked`, clippy, fmt; no spec text moves (check: delta empty of requirements)
- [ ] Log entry and archive
