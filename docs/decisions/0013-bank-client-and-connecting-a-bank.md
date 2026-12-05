# ADR-0013: Bank client and connecting a bank

- **Status:** Accepted
- **Date:** 2026-12-02

## Context

The engine reads bank data through Plaid with the owner's own Plaid keys ([ADR-0007](0007-secret-storage.md)). It runs on the owner's machine and has no public address ([ADR-0010](0010-process-architecture.md)). This record settles how the engine calls Plaid from Rust and how the owner connects a bank.

The following was checked on 2026-12-02.

- **Plaid publishes no Rust library.** Its official libraries are for Node, Python, Ruby, Java, and Go. Plaid states that community libraries "are not officially supported by Plaid".
- **The community Rust package is not maintained for this use.** The `plaid` package was last released on 2025-01-21 and no other package depends on it. It covers the whole Plaid API, where the engine needs seven calls.
- **Plaid does not break existing fields.** Its versioning policy lists "Adding new data elements to existing response schemas" and adding new enum values as changes that are not breaking.
- **Fetching transactions has one rule about failures.** When a call fails while an update is being fetched in pages, "the entire pagination request loop must be restarted beginning with the cursor for the first page of the update".
- **Plaid can host the sign-in page.** With Hosted Link, "there is no frontend integration required (or possible)". Plaid states that "it is no longer necessary to request that your account manager enable Hosted Link", and that it "is fully supported with all Plaid products and Link flows (including update mode)", with exceptions the engine does not use. Banks that send the owner to their own site to sign in need no return address registered for Hosted Link.
- **The result can be fetched.** Plaid states that webhooks "are strongly recommended when using Hosted Link". A webhook needs a public address. The result is also available from `/link/token/get` "for up to six hours after the session has ended".
- **The Trial plan reaches real banks.** It gives "Free access, with a limit of 10 Production Items". The registration that such banks otherwise require is not needed on a Trial plan, and Chase is named as reachable on it.
- **It can be tried without a real bank.** "You can test Hosted Link in Production or Sandbox", and use of the Sandbox "is always free".
- **A page served by the engine would also work in a desktop browser.** Plaid states that these sign-ins "will function properly on web even if you don't set up a redirect URI", through a pop-up window.

## Decision

1. **The engine calls Plaid through a small client written in the project.** It covers seven calls: create a sign-in session, read a session's result, exchange the result for an access token, fetch transaction changes, read accounts, read the state of a connection, and remove a connection.
2. **The client reads only the fields the engine uses.** A field or value it does not know never causes a failure.
3. **The bookmark for transaction changes moves forward only when a whole update has been stored.** When a call fails partway, the engine starts that update again from the bookmark it holds. Pages it already stored are harmless to receive again, because a transaction the engine already holds is updated and not added.
4. **The client is tested against Plaid's Sandbox.**
5. **The owner connects a bank on a page hosted by Plaid.** The owner runs the connect command. The engine asks Plaid for a sign-in session and prints its web address. The owner opens it in a browser, on any device, and signs in. The engine asks Plaid for the result until the session finishes or its address expires, then stores the access token.
6. **Repairing a broken connection uses the same steps.**
7. **The first step of building this is to prove it in the Sandbox**, before any real bank is connected.

## Alternatives considered

- **The community Rust package.** Not maintained for a year, unused by other packages, and far larger than the seven calls needed.
- **A client generated from Plaid's API description.** It would build the whole API and add a generation step.
- **A sign-in page served by the engine.** The engine would serve a page, load Plaid's script, and receive the result on its HTTP listener, which is otherwise for agents. It stays the fallback if the hosted page cannot be used.
- **Receiving the result by webhook.** Plaid's preferred way. It needs a public address the engine does not have.

## Consequences

- A mistake in the client is the project's own. The Sandbox tests are the protection.
- No step of connecting a bank uses the engine's HTTP listener. Every owner command stays on the owner-only channel.
- The owner can sign in on a phone, where a bank's own application may be installed.
- The engine depends on the way of fetching the result that Plaid describes as secondary.
- A real connection on the Trial plan uses one of ten that are never given back, so development uses the Sandbox.

## Open items

- Confirmation in the Sandbox, and then on a Trial account, that the hosted page and fetching the result work as documented. Plaid's documentation does not state that the Trial plan includes the hosted page.
- How often the engine asks Plaid for the result while the owner signs in, and how long a sign-in address stays valid. The default is 30 minutes.
