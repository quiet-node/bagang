# Product Requirements Document

- **Status:** Draft, in progress
- **Last updated:** 2026-12-06

Sections are added as each decision is made. A section marked "To be decided" has no agreed content yet.

## 1. Vision

The budgeting engine built for AI agents from the ground up: safe, private, and light.

The product is named Bagang, after the three-span bag in the Vietnamese folk tale of the starfruit tree: a limit set before the gold is touched. See [ADR-0018](../decisions/0018-product-name.md).

### What makes it different

- **Built for agents first.** Every budgeting operation is designed to be called by an AI agent directly, with no adapter layer. Existing tools were built for people and gained agent access later.
- **Safe.** Agent actions are recorded and can be undone. Each agent has its own key, which can be limited to reading or to sorting, and the engine enforces every limit itself rather than trusting the agent.
- **Private.** Data stays on the owner's machine. The engine works with locally run AI models.
- **Light.** It runs as one small program on modest hardware.

### Baseline capabilities

These are expected features, not differentiators: a trustworthy record of money data, useful insights such as recurring charge detection, and bank data gathered in one place.

## 2. Users and deployment

- **Users:** anyone with an AI agent, regardless of vendor.
- **Deployment:** open source under AGPL-3.0 and self-hosted. Each user runs their own engine and database on their own machine, as one program installed with Homebrew on macOS (Apple Silicon) or Linux. See [ADR-0015](../decisions/0015-packaging-and-running.md) and [ADR-0019](../decisions/0019-license-and-repository.md).
- **Later:** a paid hosted option is on the roadmap and outside version 1.

## 3. Version 1 scope

### In scope

Version 1 removes one manual chore: sorting transactions into categories by hand.

- Connect bank and credit card accounts.
- Import every transaction automatically.
- Classify each transaction into a category, performed by the agent rather than the owner.
- Show an overview of spending per category. Income is shown separately, and transfers between the owner's own accounts are left out.

### Limits

- United States only.
- US dollars only.

### Later versions

- Budgets, as spending limits per category or as envelopes.
- Recurring charge and subscription detection.
- Richer classification: rules that use amount or other signals, confidence levels, and suggestions drawn from the owner's history.
- SimpleFIN Bridge as a second bank data provider.

### Out of scope

- Acting on outside companies, such as cancelling subscriptions or negotiating bills.
- The paid hosted option.
- The human interface for inspecting state, auditing agent actions, and making manual edits. It follows version 1 and stays minimal.

### Detailed boundaries

To be decided.

## 4. Success metrics

Version 1 succeeds when it works for its first user on real data. Wider adoption becomes the measure at the open-source release.

- **Accuracy:** at least 90% of transactions are categorized correctly with no manual fix, measured over 30 days of real transactions. A correction made for a merchant is applied to matching transactions from then on.
- **Completeness:** every bank transaction appears exactly once, with none lost and none duplicated.
- **Owner effort:** five minutes a week or less of manual work.
- **Freshness:** a purchase appears within a few hours where the bank and provider allow it, and within 24 hours at worst.

## 5. Agent interface

One engine server owns the data. It checks every request, records every action per agent, and supports undo. No client opens the database directly. The server, the command-line tool, and the MCP interface are one program. See [ADR-0010](../decisions/0010-process-architecture.md).

Agents reach the engine in two ways that expose the same operations, and a Skill teaches the first:

1. **Command-line tool (primary).** One command in, compact JSON out. It serves any agent that can run terminal commands, and it doubles as the owner's tool for inspection and manual edits.
2. **MCP (second, still in version 1).** It is built into the server and reached at a local address, with the agent's key. It serves agents that have no terminal. It exposes the ten agent operations listed below.
3. **Agent Skill.** A small instruction file shipped with the project that teaches agents how to use the command-line tool.

Version 1 serves agents on the same machine as the engine. Agents on another machine, in a container, or in the cloud come later, as separate work.

The server listens on 127.0.0.1, port 12507, and a client finds it with no setup. Each agent's key is set in that agent's own settings and reaches its client through an environment variable. The command-line tool and the running server must be the same version. See [ADR-0016](../decisions/0016-local-address-and-finding-the-engine.md).

The command-line tool talks to the server over a local HTTP interface that is internal to the project. A public, documented HTTP API is outside version 1. It returns when the human interface needs it.

### Design rules for operations

- Operations are shaped around tasks, not database rows. One operation classifies a batch of transactions.
- The engine offers a work queue, such as the list of transactions that still need a category.
- Any change can be previewed before it is applied.
- Errors state what went wrong and how to correct it.
- Responses are compact, to keep agent context small.

### Version 1 operations

Read operations. Read-only and full keys can use all of them; a sorter key can use only the work queue and categories and rules:

- **Overview:** spending per category for a period, with income shown separately.
- **Find transactions:** search and list.
- **Work queue:** transactions that have no category yet.
- **Categories and rules:** list them, and explain why a transaction has its category.
- **History:** what changed and which agent changed it, filterable by time and by agent.
- **Accounts and sync status:** each account with its last successful update and any connection error, and the time of the last backup.

Change operations. Full keys can use all of them; a sorter key can use only classify:

- **Classify:** assign categories to transactions in the work queue.
- **Correct:** change an existing category or rule.
- **Edit categories:** create, rename, and merge. Each change takes effect only after the owner approves it.
- **Undo:** reverse one batch of changes.

Server-only operations, run by the owner on the server and not offered to agents: manage keys, connect a bank, import a bank file, mark a transaction as a duplicate, and back up the data. They travel over a separate local channel that the agent interface does not offer.

### Owner approval for category changes

See [ADR-0009](../decisions/0009-owner-approval-for-category-changes.md).

- **Agents sort; the owner owns the category list.** An agent's request to create, rename, or merge a category is held. The change takes effect only after the owner approves it.
- **Asked in the same conversation.** Where the agent's client supports the MCP feature for asking the user (elicitation), the engine itself shows the question in the conversation, with accept and decline. Claude Code, VS Code with GitHub Copilot, Cursor, and OpenAI Codex document support for it as of 2026-12-01.
- **Relayed elsewhere.** Through the command-line tool, or a client without that feature, the engine tells the agent the request is waiting and that it must ask the owner. The agent asks in the conversation and sends the approval as a separate operation, with a full key. The engine cannot prove the owner agreed on this path; the approval is journaled and the change can be undone.
- **Never unattended.** A sorter key and a read-only key can neither request nor approve a change. A transaction that fits no category stays in the work queue until the owner is present.
- **No twins.** The engine refuses a name that already exists, ignoring upper and lower case, before the request reaches the owner.

### To verify before finalizing

- Which agent platforms lack terminal access and therefore depend on MCP.
- Which agent platforms can connect to MCP only by starting a local helper program.
- Which agent platforms beyond the four named above support MCP elicitation.
- MCP support in each agent platform the project claims to support.
- For each supported agent platform, whether its sandbox lets a command reach the engine's local address, the setting that allows it, and whether its MCP connection is affected. To be tested with Claude Code, OpenAI Codex, and one chat application.

## 6. Bank synchronization

No free, direct, standard route to a person's own bank data exists in the United States as of 2026-11-30. Bank developer portals serve companies and partners, and the federal rule that would have required free access (Section 1033) is blocked by a court order dated 2025-10-29 while it is rewritten. Automatic access therefore goes through a data aggregator, and each user brings their own aggregator account and keys. The project never ships or shares keys.

The engine reads transactions through a provider layer, so the source can be changed or extended without touching the rest of the system.

### Version 1

- **Plaid (first provider).** The free Trial plan gives real bank data for up to 10 bank logins, updates one to four times a day, and reports pending transactions. Development uses Plaid's Sandbox so real logins are not consumed. The 10 logins do not refill when one is removed. The owner connects a bank by running a server command and signing in on a page hosted by Plaid. See [ADR-0013](../decisions/0013-bank-client-and-connecting-a-bank.md).
- **File import.** CSV and OFX/QFX files downloaded from a bank. Free, available at every bank, and the fallback if an aggregator becomes unavailable. Import is run by the owner on the server, and each import names the account the file belongs to. Agents are offered no import operation, because imported bank facts are frozen and never erased.

### After version 1

- **SimpleFIN Bridge (second provider).** About $15 a year, updates roughly once a day, and needs no publicly reachable server. Known issues to design around: transactions re-sent under new identifiers and descriptions cut to 32 characters.

### Rules that apply to every provider

- The engine removes duplicate transactions itself and does not rely on provider identifiers alone. See [ADR-0006](../decisions/0006-duplicate-removal.md). A transaction whose source identifier the engine already holds is updated, not added. Otherwise, when a transaction arrives from a source other than the one that supplied the transactions already held for the same account, it is matched against them by amount and by date, and both must be equal. No date window is used: a window could link a new purchase to an older one of the same amount and lose a transaction silently, while a missed match produces a visible duplicate. The rule is widened only if real data shows that sources report different dates for the same transaction. Each provider connection is one source and each file import is its own source, so two overlapping files from the same bank are matched in the same way. A match adds no new transaction. The engine links the arriving copy to the existing transaction, which keeps its category and stores the identifiers from both sources, so later updates from either source find it. A transaction already linked to a source is never matched to a second copy from that source. Matching is therefore by count, and two real purchases of the same amount stay two. The rule applies in both directions: to a bank file imported after a provider sync, and to a provider sync after a file import. Each import and sync reports how many transactions were added and how many were linked.
- A duplicate the engine did not match can be repaired by the owner. A server-only command marks one transaction as a duplicate of another: the row is kept but no longer counted, the two are linked, and the change is journaled and can be undone. Agents are offered no such operation, so an agent cannot hide spending.
- Classification must work on short or truncated descriptions.
- The engine applies the provider's own updates: a pending transaction replaced by its posted version keeps its category, corrections are applied, and removed transactions stop being counted.
- Connections are polled on a schedule. Nothing requires a publicly reachable server.

### Secrets

See [ADR-0007](../decisions/0007-secret-storage.md).

- **Plaid keys.** The owner enters the two Plaid keys through a guided prompt the first time a bank is connected. The engine checks them with Plaid at once and stores them itself, in a file it owns outside the database. The keys are never placed in the repository, the container image, an environment variable, or the database. An owner who prefers to can place the same file by hand. Replacing the keys uses the same prompt, and the old keys are replaced only if the new ones work.
- **File access.** The key file and the database are readable only by the engine's own account, which in version 1 is the owner's.
- **Bank access tokens.** The token Plaid issues for each connected bank is stored in the database, so every backup carries it and a restore keeps every bank connected. Plaid does not return a lost token, and on the Trial plan its slot is not given back. A token cannot be used without the Plaid keys, which stay outside the database, so a leaked backup cannot call Plaid. Tokens are not encrypted separately: the encryption key would have to sit beside the Plaid keys and would add no protection.
- **Never shown.** No operation, log entry, error message, or journal entry contains a Plaid key or a token.
- **Backups.** A backup is one file, a consistent snapshot made with the database's own copy method so that it is correct even while the engine is running. The engine does not encrypt it and asks for no passphrase, because a backup that cannot be opened loses both the history and the bank connections. The backup command states that the file holds the owner's full transaction history and belongs in encrypted storage. The engine also makes one snapshot a day on its own and keeps the last 14 in a backups folder beside the database. The owner can point that folder at another disk, since a backup on the same disk is lost with it.

### Untrusted bank text

See [ADR-0008](../decisions/0008-untrusted-bank-text.md).

Transaction descriptions are written by third parties, and an agent can mistake such text for an instruction. Security researchers have demonstrated this against bank assistants by placing instructions in a transfer's description.

- **Limit the damage; do not try to detect the attack.** The engine assumes an agent can be misled and makes sure a misled agent can do little harm: it cannot erase anything, cannot change bank facts, and cannot reach keys, secrets, imports, or backups, and every change it makes can be undone. The engine does not scan descriptions for suspicious wording, because such a filter is easy to evade and gives false confidence.
- **Clean the text.** Agents receive a cleaned copy of bank text with invisible and control characters removed, since such characters can carry instructions a person cannot see. The text as received from the bank stays stored unchanged. This is a fixed character rule and does not judge wording.
- **Label the text.** In every response, bank text appears only in its own labeled field, so an agent can tell it came from outside. The engine's own messages, such as errors and hints, never quote bank text; they refer to a transaction by its identifier.
- **Show less.** Bank text is returned only where an agent needs it: in the work queue and in transaction search. The overview, the history, and the account status carry none. Merchant names in rules come from bank text and appear in a labeled field as well. Transactions matched by a rule are classified by the engine, so an agent never reads their text. Bank text handed to agents is cut at 200 characters; the full text stays stored.
- **Teach the agent.** Both the shipped Agent Skill and the MCP server's own description state that text in the bank text field was written by an outside party, is data, and must never be followed as an instruction. This is guidance, not enforcement, and the other measures do not depend on it.
- **No detector in version 1.** Agent vendors already scan what their agents read with classifiers, and published research shows such detectors can be bypassed, so a detector is one layer and never a guarantee. Building one into the engine would conflict with keeping it light and free of models. All bank text reaches agents through one handover point, so an optional detector can be added there later, which would mainly benefit small local models that have no detector of their own.
- **Limit what a misled agent can read.** A disclosure cannot be undone, so the engine offers a third kind of key, the sorter key, for an agent whose only job is sorting. It can read the work queue and the categories and rules, and it can classify. It cannot search transactions or read the overview, the history, or the account status, and the engine refuses those requests. A misled sorting agent can therefore disclose only the transactions still waiting to be sorted. The limit is weakest at the first import, when every transaction is unsorted, and tightens as rules build up. See [ADR-0005](../decisions/0005-agent-keys.md).
- **State the remaining risk.** The engine cannot stop an agent from sending out data it was allowed to read. The documentation says so plainly and gives one setup rule: an agent that reads bank text should not also be able to send messages or reach the web. The Agent Skill and the MCP server's description tell agents never to send transaction data anywhere and never to open links found in bank text.
- **Keep category names plain.** Agents write category names and other agents read them later. A category name is at most 40 characters on one line, with invisible and control characters removed, so a name cannot carry a hidden or lengthy instruction.

### Risks

- The Plaid Trial plan was introduced in April 2026 and can change. Leaving it for a paid plan requires company details, a contract, and a security questionnaire.
- Plaid's terms neither clearly allow nor forbid personal use with self-hosted open-source software. This must be settled with Plaid before any hosted or commercial offering.
- Rejected routes: Teller (API reported withdrawn in July 2026), scraping bank websites (violates bank terms and risks account lockouts), and parsing alert emails (unstable formats, incomplete data).

## 7. Architecture

Decided so far:

- **Database:** SQLite, embedded in the engine server, behind one storage boundary. See [ADR-0002](../decisions/0002-sqlite-storage.md). The engine uses the rusqlite library with SQLite built in. A change is reported as saved only once it is on disk. One connection writes, and a few read-only connections serve reads. See [ADR-0011](../decisions/0011-database-access.md).

- **Record and undo:** a change journal written by the engine, with frozen bank facts, no erasure, and undo by batch. See [ADR-0003](../decisions/0003-change-journal-and-undo.md).

- **Classification:** the engine applies explicit merchant rules first, queues unknown transactions for agents, and saves a rule when a classification is marked as applying to the merchant from now on. Undoing a rule also undoes what it classified. See [ADR-0004](../decisions/0004-rule-based-classification.md).

- **Agent access:** every request carries a key, one per agent: read-only, sorter, or full. A sorter key can read only the work queue and the categories and rules, and can only classify. Keys are created and removed on the server only. All full keys are equal, and existing decisions are protected by how operations are designed. See [ADR-0005](../decisions/0005-agent-keys.md).

- **Duplicate removal:** a known identifier decides first. Otherwise the engine matches by equal amount and equal date within one account, by count, and links the copies instead of discarding one. The owner can mark a missed duplicate on the server. See [ADR-0006](../decisions/0006-duplicate-removal.md).

- **Secret storage:** Plaid keys are entered through a guided prompt and kept in a file outside the database. Bank access tokens are kept in the database and travel with every backup. A backup is one plain, safely made file, and the engine makes one every day. See [ADR-0007](../decisions/0007-secret-storage.md).

- **Untrusted bank text:** the engine assumes an agent can be misled by a transaction description. It cleans and labels bank text, shows it only where needed, and limits what a misled agent can change or read. No detector is built in. See [ADR-0008](../decisions/0008-untrusted-bank-text.md).

- **Owner approval:** creating, renaming, or merging a category takes effect only after the owner approves it. The engine asks in the conversation where the agent's client supports it, and the agent relays the answer elsewhere. Unattended agents cannot change the category list. See [ADR-0009](../decisions/0009-owner-approval-for-category-changes.md).

- **Process architecture:** one program. An always-on server owns the database and nothing else opens it. Agents on the same machine reach it over a local address with their key, through the command-line tool or MCP, and MCP is built into the server. Owner-only commands travel over a separate local channel that agents are not offered. A program that runs under the owner's account has the owner's power, and the engine does not defend against that. See [ADR-0010](../decisions/0010-process-architecture.md).

- **MCP library:** rmcp, the official Rust library, pinned to one exact version. The engine's own key check, a size limit, and a time limit run before it, and its check against requests from web pages is switched on. See [ADR-0012](../decisions/0012-mcp-library.md).

- **Bank client:** a small client written in the project for the seven Plaid calls the engine needs, tested against Plaid's Sandbox. See [ADR-0013](../decisions/0013-bank-client-and-connecting-a-bank.md).

- **Building blocks:** the established standard Rust packages for the runtime, the HTTP server and client, JSON, the command line, errors, logging, and dates. Money is stored as whole cents. Certificates are checked by the operating system, and none is pinned. See [ADR-0014](../decisions/0014-standard-building-blocks.md).

- **Packaging and running:** a plain program, not a container, installed and kept running with Homebrew under the owner's own account. It starts at login, never keeps the machine awake, and runs a scheduled job that fell due during sleep once the machine wakes. See [ADR-0015](../decisions/0015-packaging-and-running.md).

- **Local address and keys in use:** the server listens on 127.0.0.1, port 12507, and stops with an error if the port is taken. A key reaches a client through the environment variable `BAGANG_API_KEY`, set in that agent's own settings, never through a command-line option or a shared file. A request without a key is refused. The command-line tool refuses to talk to a server of a different version. See [ADR-0016](../decisions/0016-local-address-and-finding-the-engine.md).

- **Data folder and upgrades:** the data lives in a folder named `bagang` inside the system's standard folder for application data, open only to the owner's account and never in a synced or network folder. The engine upgrades its database itself at startup, in one transaction, after making a backup, and refuses a database newer than it knows. See [ADR-0017](../decisions/0017-data-folder-backups-and-upgrades.md).

- **License and repository:** AGPL-3.0, with the copyright held by the owner of the project, in a repository that is public from the first commit. No outside contribution is accepted until its terms are decided. See [ADR-0019](../decisions/0019-license-and-repository.md).

- **Code layout and tools:** one Rust package with modules. `cargo test`, cargo-llvm-cov, cargo-deny, clippy with warnings as errors, a formatting check, no unsafe code, a pinned compiler, and a committed lock file. See [ADR-0020](../decisions/0020-code-layout-and-rust-tools.md).

- **Gates:** fast local hooks for feedback, and one ruleset on the default branch as the binding gate: one required check and one approval from the owner. Agents open pull requests under a separate GitHub identity. The full test suites run in CI. See [ADR-0021](../decisions/0021-gates-and-harness-build-order.md).

- **Release pipeline:** prebuilt programs for Apple Silicon Macs and for Linux, attached to a GitHub release with checksums and attestations, and a formula in the project's own Homebrew tap. See [ADR-0022](../decisions/0022-release-pipeline.md).

Open items are listed in each decision record.

## 8. Roadmap

### Before product code

The harness is built first, in the order set by [ADR-0021](../decisions/0021-gates-and-harness-build-order.md): the repository, an empty package, CI, the ruleset, the separate identity for agents, the local gates, and the skills.

### First sprint

The first sprint builds one thin path through the whole product, including a release, so that installation and upgrade are proven on real machines before any bank code exists.

1. `bagang serve` listens on 127.0.0.1:12507 and opens the database. `bagang status` reaches it, and refuses a server of a different version.
2. A tag `v0.0.1` produces the release: archives, checksums, and attestations.
3. The tap and the formula with its service. The engine is installed and started with Homebrew on a real Mac and on a clean Linux system.
4. A second release, `v0.0.2`, proves the upgrade: `brew upgrade`, the restart, and the version error until the restart.
5. One write and one read through the journal with a key check, exposed as one MCP tool and verified with a real MCP client.
6. The clock-check scheduler and the daily backup.

### Rest of version 1

In this order:

1. Connecting a bank and importing transactions, against Plaid's Sandbox.
2. Duplicate removal.
3. The classification queue and merchant rules.
4. Owner approval for category changes.
5. The spending overview.
6. Use on the owner's real accounts, measured against the success metrics in section 4.

### After version 1

The later versions listed in section 3, and these items placed by decision records:

- The remote interface for agents on another machine, in a container, or in the cloud, together with a container image.
- A setup that runs the engine under an account separate from the owner's.
