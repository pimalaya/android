---
cairn: change
id: a-gateway-error-after-a-send
status: active
created: 2026-12-07
---

# A gateway error after a send is pinned end to end

## Why

Owner point (a) of coroutine-v2's step D review read a Graph `sendMail` or a Gmail send answered 500, 502, 503 or 504 after going out whole as not taken, so that a retry could send the message twice: `send_taken` (rust/src/mail/msgraph.rs, rust/src/mail/gmail.rs) lists every `Api(_)` as not taken.

Read again on 2026-12-07, the verdict is right and the point does not hold. `send_taken` says only whether the request went out whole; the verdict is made one level up, in rust/src/mail/session.rs `Refused::http`, by `uncertain(status, taken)`: a status of 500, 502, 503 or 504 is uncertain whatever `taken` says, and the status reaches it through `coroutine_error`, whose `http_status` reads `MsgraphSendError::status()` and `GmailSendError::status()` (boxed `Api` included). That is cairn/spec/mail.md, "A send that may have gone waits for the user": "or when a 500, 502, 503 or 504 answered". client/throttle.rs does not send a non-idempotent request again on a 503 either.

What is missing is a test showing it through the whole path: `session::tests::a_send_is_uncertain_without_a_verdict` pins `uncertain` alone, and no Graph or Gmail send test answers a 5xx and reads the parked row. A later change to `send_taken`, `http_status` or the boxed `Api` variants could break the rule with every test green.

## What

1. A drain test per provider: Graph `sendMail` answered 503 (and 502), Gmail `messages.send` answered 500, each through `Client` over `FakeServer`; the row is parked as *May have been sent* (`unconfirmed: `) and the next drain does not hand it over. A 429 with `Retry-After` keeps the row pending (throttled before any work).
2. Each test seen failing under a mutation on a scratch copy: `uncertain` reading `taken` alone, and `http_status` dropping the Graph or Gmail arm.
3. The doc of `send_taken` in both files says it answers whether the request went whole, the 5xx rule living in `Refused::http`.

No production behaviour moves. Cost: about 120 lines of tests, one session.

## Not in scope

The verdict of a send whose own request was refused with a 4xx naming the request, and the throttle's retry budget, both already specified.
