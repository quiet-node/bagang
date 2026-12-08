# ADR-0005: Agent keys: read-only, sorter, or full

- **Status:** Accepted
- **Date:** 2026-11-30
- **Amended:** 2026-12-01, sorter key added; approval for category changes added
- **Amended:** 2026-12-02, key format added
- **Amended:** 2026-12-05, key prefixes settled ([ADR-0018](0018-product-name.md))
- **Amended:** 2026-12-06, undo limited by channel, trust boundary stated, sorter kept off transfer categories, no key approves a category change, key text form settled, keys managed by owner command, key creation not undoable, sorter refused an explanation of a category ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-08, what counts as an agent with no terminal or a confined agent defined as a test of each agent; an agent not shown to pass it has the owner's power (readiness audit, finding SEC-3)
- **Amended:** 2026-12-08, the test of an agent also covers other agents' keys and the files the owner's account runs or loads, and states what it cannot cover (decision 9; readiness audit, finding SEC-3)

## Context

The engine is a server, so other programs on the same machine or network can reach it. It must refuse callers it does not know, record which agent made each change, and let one agent be cut off without affecting the others.

Agents are built on models of very different quality, and a model can ignore instructions. Limits therefore have to be enforced by the engine itself.

In normal use the owner acts through an agent: the owner states a wish in conversation and the agent sends the request with its own key. The engine cannot tell the owner's wish from an agent's own decision, so no protection may depend on identifying the owner.

Transaction descriptions are written by third parties and can mislead an agent that reads them. A misled agent may disclose whatever it is allowed to read, and a disclosure cannot be undone.

## Decision

1. **Every request carries a key.** The engine refuses a request without a valid key. Owner commands, which reach the engine only on the owner's Unix socket, need no key ([ADR-0010](0010-process-architecture.md)).
2. **Each agent has its own named key.** The name identifies the agent as the actor of its batches in the change journal, and a key can be removed without affecting other agents. A key name is never reused, even after its key is removed, so a name in the journal always means one key.
3. **The engine generates keys and stores only a one-way hash.** A key is shown once, when it is created. A key is a readable prefix that names the product and the kind of key, followed by 32 random bytes from the operating system written as 64 lowercase hexadecimal characters. The prefixes are `bagang_readonly_`, `bagang_sorter_`, and `bagang_full_`. The engine stores the SHA-256 hash of the key with its name and kind. It checks a request by hashing the key the request carries and looking that hash up.
4. **Keys are managed by owner command only.** The owner creates, lists, and removes keys with owner commands, which travel only on the owner channel ([ADR-0010](0010-process-architecture.md) decision 6). Agents are offered no operation for it. Creating and removing a key are both journaled, and neither can be undone. A key created by mistake is removed ([ADR-0003](0003-change-journal-and-undo.md)).
5. **A key is read-only, sorter, or full.** The kind is set when the key is created.
   - **Read-only:** every read operation. No changes.
   - **Sorter:** read the work queue, list the categories and rules, and classify into spending and income categories only. A category of the transfer kind needs a full key. It cannot ask why a transaction has its category; that needs a read-only or full key ([ADR-0025](0025-operation-contract.md) decision 23). Nothing else. It is meant for an agent that sorts transactions unattended.
   - **Full:** every operation available to agents.
6. **All full keys are equal.** There is no owner identity among keys. A full key can undo only a batch created by an agent change operation: classify, correct, or an earlier agent undo. It cannot undo a provider sync or an owner command, and it cannot undo a change to the category list ([ADR-0003](0003-change-journal-and-undo.md)). No key of any kind approves a change to the category list: creating, renaming, merging, or changing the kind of a category. An agent can request such a change; the approval comes only from the client's own dialog or from an owner command ([ADR-0009](0009-owner-approval-for-category-changes.md)).
7. **Existing decisions are protected by how operations are designed, not by identity.** Classification acts only on unclassified transactions, and changing an existing decision is a separate, explicit operation ([ADR-0004](0004-rule-based-classification.md)). Every change is journaled, and an agent's own changes can be undone ([ADR-0003](0003-change-journal-and-undo.md)).
8. **The engine server enforces all of this.** The check runs on every operation, for every client. A refused request is recorded as a line in the engine's log file, not in the database, with the agent and the reason ([ADR-0003](0003-change-journal-and-undo.md)).
9. **These limits hold only against an agent that cannot run programs under the owner's account.** That is an agent connected through MCP with no terminal, or an agent whose commands are confined by a sandbox. An agent counts as having no terminal, or as confined, only when a test of that agent shows that none of its tools, its shell and its own file tools alike, can do any of these:
   - read or write a file in the data folder or in the backups folder, `settings.json` among them;
   - connect to `owner.sock`;
   - read a file that holds another agent's key, such as that agent's own settings ([ADR-0016](0016-local-address-and-finding-the-engine.md) decision 8);
   - write a file outside its own workspace, the folder it was started in, that the owner's account runs or loads, such as a shell startup file, a launch agent or a systemd user unit, the settings of an agent client such as `~/.claude`, or the installed `bagang` program;
   - write a git hook in any repository, its own workspace included, because the owner's account runs it at the owner's next commit.

   The result of each test is recorded for that agent in section 5 of the [product requirements](../prd/product-requirements.md). An agent not shown to meet all of them is treated as an agent that can run programs under the owner's account. The test cannot cover a finished backup that the owner copies outside the backups folder ([ADR-0017](0017-data-folder-backups-and-upgrades.md) decision 4), because it cannot know where the copy is: such a copy holds the whole database, and the owner keeps it where no agent's tools reach. An agent that can send its own requests to the MCP path can answer a category approval itself; that is a risk [ADR-0009](0009-owner-approval-for-category-changes.md) accepts, and it is outside this test. A tool's default sandbox is never assumed to meet them: a sandbox can limit writes and the network and still let a command read the data folder, and it can confine the shell and not the agent's own file tools. An agent that can run programs under the owner's account has the owner's power: it can reach the owner channel, the database file, and the Plaid key file, and no key limits it ([ADR-0010](0010-process-architecture.md)). An agent that works unattended, or that reads bank text, is therefore connected through MCP and is given no terminal under the owner's account. The command-line tool is for the owner and for agents the owner supervises.

## Alternatives considered

- **No keys, or one shared password.** Any program that reaches the server could read the data, or the journal could not tell agents apart and one agent could not be cut off alone.
- **Three cumulative levels (read, classify, manage).** The split between classifying and managing restricts only actions that undo already reverses, and no demand for it was found. The sorter key is different: it limits reading, and a disclosure cannot be undone.
- **Read-only and full keys only.** An unattended sorting agent would hold a key that reads the whole history. Stripe's documentation, checked on 2026-12-01, recommends restricted keys for keys given to AI agents.
- **An owner identity with a passphrase and an approval list.** The owner acts through agents, so a separate owner path would rarely be used, and approving each of the owner's own corrections conflicts with the owner-effort goal.
- **Fine-grained permissions per operation.** More to configure and to get wrong than a single household needs.
- **A slow password hash, a checksum inside the key, or a separate key identifier.** The following was checked on 2026-12-02. NIST requires a slow, salted hash only for secrets shorter than 112 bits, and a key here holds 256 random bits; Gitea stores the SHA-256 hash of its tokens. GitHub adds a checksum to its tokens to serve its secret scanners, and the engine has none. A separate identifier protects a lookup made with the key itself, and the engine looks up the hash.
- **Short codes or a hyphen in the prefix.** The following was checked on 2026-12-05. GitHub separates the prefix of its tokens with an underscore because "An underscore is not a Base64 character" and it "will reliably select the whole token when you double click on it". Whole words match the names of the three kinds of key used everywhere else.
- **Base64url or base62 for the random bytes.** Base64url uses the hyphen, which stops a double click from selecting the whole key. Base62 avoids it too, but lowercase hexadecimal is simpler and keeps all 256 bits.
- **A full key can undo any batch.** This was decision 6 until 2026-12-06. It let an agent undo a key removal, a provider sync, or an owner action, and change the category list through undo without the owner's approval.
- **A sorter key that classifies into any category.** An unattended sorter could then move spending into a transfer category, out of the spending totals.

## Consequences

- The check is one lookup per request.
- A read-only or full key does not limit what an agent can read, so it does not prevent an agent from disclosing data it was given.
- A sorter key limits a disclosure to the transactions still waiting to be sorted and to the merchant text held in rules. The first is every transaction at the first import, and fewer as rules build up.
- A program running under the owner's account on the server machine can run the owner commands and reach the database file and the Plaid key file. The engine does not defend against that. Running the engine under a separate account, which stays on the roadmap, is the measure that closes this gap.
- A hosted offering with several users needs real user identity. That work is deferred until such an offering is built.

## Open items

- Which agents are supported, chosen by the owner from the agents whose test under decision 9 is recorded.
