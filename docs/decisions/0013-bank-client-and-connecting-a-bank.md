# ADR-0013: Bank client and connecting a bank

- **Status:** Accepted
- **Date:** 2026-12-02
- **Amended:** 2026-12-06, an update and its bookmark stored in one transaction, recorded tests and a separate live Sandbox workflow, repair through update mode, 730 days of history, first-sync status, unknown accounts and other currencies skipped, the bank poll every 4 hours, connecting owned by the server, one Plaid environment per data folder, the pending link and its order, undo of a carried category, removing a connection with its links kept live, a reconnect that rejoins a closed account, a connection the provider no longer knows, Trial eligibility ([foundation audit](../audit/2026-12-06-foundation-audit.md))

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

The following was checked on 2026-12-06.

- **Only some Plaid accounts can use the Trial plan.** It is open to teams in the United States or Canada created on or after 2026-04-15 that have had no earlier Production access. Moving from the Trial plan to a paid plan is one way, and the subscription is billed from then.
- **History depth is set once.** A sign-in session asks for a number of days of transaction history. The default is 90 days, and it cannot be changed after the connection is made. Some banks return less than was asked for.
- **The first fetch can be empty.** Right after a connection is made, a fetch of transaction changes can return nothing while Plaid is still loading the history. Each response carries an update status, `transactions_update_status`, which reads `HISTORICAL_UPDATE_COMPLETE` once the whole history is loaded.
- **A posted transaction names the pending one it replaces.** Plaid gives it the field `pending_transaction_id`. The field can be empty.
- **Repair has its own mode.** Plaid's update mode opens a sign-in session for a connection that already exists, so the owner signs in again without a new connection being made. Plaid reports a connection that needs it with the error `ITEM_LOGIN_REQUIRED`.
- **An account's identifier can change.** Plaid may give an account a new `account_id` when it cannot match the account to the one it knew.

## Decision

1. **The engine calls Plaid through a small client written in the project.** It covers seven calls: create a sign-in session, read a session's result, exchange the result for an access token, fetch transaction changes, read accounts, read the state of a connection, and remove a connection.
2. **The client reads only the fields the engine uses.** A field or value it does not know never causes a failure.
3. **An update and its bookmark are stored together, in one write transaction, after the last page has arrived.** The engine holds every page of one update in memory. After the last page it applies the added, modified, and removed transactions together with the new bookmark in one write transaction. When a call fails partway, the engine drops the pages it holds and starts that update again from the bookmark it holds. An update that changes nothing writes no journal entry. A removal marks only this connection's link to the transaction as removed; the transaction stops being counted only when it has no other live link ([ADR-0023](0023-data-model-and-money-rules.md) decision 5).
4. **The client is tested against recorded responses on every pull request.** The tests replay Plaid responses that were recorded once, so they need no network and no keys. Calls to the live Sandbox run in a separate workflow that the owner starts, with Sandbox keys held as repository secrets. That workflow is not part of the required check ([ADR-0021](0021-gates-and-harness-build-order.md)). It covers connecting, a first sync, a pending transaction that posts, and a repair after Plaid's Sandbox resets the login.
5. **The owner connects a bank on a page hosted by Plaid, and the server owns the connection step.** The owner runs the connect command on the owner channel ([ADR-0010](0010-process-architecture.md)). The server asks Plaid for a sign-in session, stores it, and the command prints its web address. Every sign-in session asks for 730 days of history; some banks return less. The owner opens the address in a browser, on any device, and signs in. The server asks Plaid for the result until the session finishes or its address expires, then stores the access token. Because the server holds the session, a command that is closed or loses its connection does not strand a finished sign-in. This is the only step in which the engine creates an account from Plaid's data. Each account records the institution and the last four digits as Plaid reports them ([ADR-0023](0023-data-model-and-money-rules.md) decision 1). For each account a new connection supplies, the command shows any closed account of the same institution with the same last four digits and asks the owner whether it is the same account. On yes, the account is reopened and joined to the new connection. The new connection is a new source, so its transactions link to those already held by the ordinary matching rule of [ADR-0006](0006-duplicate-removal.md), and reconnecting a bank does not double its history. On no, a new account is created.
6. **Repairing a connection uses Plaid's update mode on the existing connection.** The engine learns that a connection needs repair from the error a fetch returns, or from reading the state of the connection during the poll, and the status reports it. The owner runs the repair command. The server creates a sign-in session from the stored access token, the owner signs in again, and the engine keeps the token it holds. No exchange takes place and no new connection is made, because a new one uses a Trial slot that is never given back.
7. **The first step of building this is to prove it in the Sandbox**, before any real bank is connected.
8. **The bank poll runs every 4 hours while the engine runs** ([ADR-0015](0015-packaging-and-running.md)).
9. **The first sync reports whether the history is complete.** The engine reads `transactions_update_status` from each fetch. Until it reads `HISTORICAL_UPDATE_COMPLETE`, the report says "initial import still running" instead of a count of zero. The scheduled poll fetches the rest.
10. **Some transactions are skipped and reported.** A transaction for an account the engine does not know is not stored, and neither is a transaction that is not in US dollars ([ADR-0023](0023-data-model-and-money-rules.md)). The sync report counts each kind as skipped.
11. **A posted transaction is linked to its pending version through `pending_transaction_id`.** The link is made in the same write transaction as the update, after its added, modified, and removed transactions have been applied. When the posted version is added as a new transaction, it takes the pending version's category. When the posted copy was linked to a transaction already held, that transaction keeps its category, and the pending version's category fills it only when it has none ([ADR-0006](0006-duplicate-removal.md) decision 10). Rules run only for a posted transaction that still has no category. A carried category is journaled on the posted transaction with the batch or rule that first set it, so undoing that batch or rule reaches the posted transaction unless its category was changed again since ([ADR-0023](0023-data-model-and-money-rules.md) decision 28). A posted transaction with an empty `pending_transaction_id` has no pending version, and no category carries over to it. A pending transaction is never matched across sources ([ADR-0006](0006-duplicate-removal.md)).
12. **One data folder holds one Plaid environment.** The environment, Sandbox or Production, is stored with the Plaid keys ([ADR-0007](0007-secret-storage.md)). Sandbox data lives in a data folder of its own, chosen with `BAGANG_DATA_DIR` ([ADR-0017](0017-data-folder-backups-and-upgrades.md)).
13. **Removing a connection is an owner command.** The engine calls Plaid's remove call and stops polling the connection. It keeps the connection, marked with the time it was removed ([ADR-0023](0023-data-model-and-money-rules.md) decision 2). Its links stay live, so its transactions stay counted. It closes the connection's accounts: a closed account keeps its history, stays counted, and accepts no import ([ADR-0024](0024-file-import.md)). Connect, repair, and remove are each one journaled batch with the owner as actor, and none of them can be undone ([ADR-0003](0003-change-journal-and-undo.md)). A connection the provider no longer knows, such as one brought back by a restore after it was removed, is marked removed in the same way at the next sync, and the sync reports it ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 15).

## Alternatives considered

- **The community Rust package.** Not maintained for a year, unused by other packages, and far larger than the seven calls needed.
- **A client generated from Plaid's API description.** It would build the whole API and add a generation step.
- **A sign-in page served by the engine.** The engine would serve a page, load Plaid's script, and receive the result on its HTTP listener, which is otherwise for agents. It stays the fallback if the hosted page cannot be used.
- **Receiving the result by webhook.** Plaid's preferred way. It needs a public address the engine does not have.
- **Storing each page as it arrives and moving the bookmark after the last page.** This was the earlier choice. If an update failed partway and was fetched again from the old bookmark, a transaction stored from an early page and removed by the provider in the meantime would not appear in the new update at all, so it would stay counted forever.
- **Testing the client against the live Sandbox on every pull request.** The required check would depend on Plaid's service being up, and every run would need the Sandbox keys.
- **Repairing a connection with the same steps as connecting.** Read literally, it makes a new connection, which uses one of the ten Trial slots that are never given back.

## Consequences

- A mistake in the client is the project's own. The tests against recorded responses, and the live Sandbox workflow, are the protection.
- No step of connecting a bank uses the engine's HTTP listener. Every owner command stays on the owner-only channel.
- The owner can open the address on a phone; whether a bank's own app is used is untested.
- The engine depends on the way of fetching the result that Plaid describes as secondary.
- A real connection on the Trial plan uses one of ten that are never given back, so development uses the Sandbox.
- History older than what the bank returns comes from bank file import ([ADR-0024](0024-file-import.md)), which [ADR-0006](0006-duplicate-removal.md) matches against the synced transactions.

## Open items

- Confirmation in the Sandbox, and then on a Trial account, that the hosted page and fetching the result work as documented. Plaid's documentation does not state that the Trial plan includes the hosted page.
- How often the engine asks Plaid for the result while the owner signs in, and how long a sign-in address stays valid. The default is 30 minutes.
- A test of one bank that sends the owner to its own site to sign in, opened on a phone, during the Sandbox and Trial check.
- What the engine does when Plaid gives a known account a new `account_id`. Such transactions are skipped and reported under decision 10, and the engine never creates an account from an unknown identifier without the owner. An owner command that links the new identifier to an existing account is built only if the case is seen on real data.
