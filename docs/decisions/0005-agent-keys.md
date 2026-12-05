# ADR-0005: Agent keys: read-only, sorter, or full

- **Status:** Accepted
- **Date:** 2026-11-30
- **Amended:** 2026-12-01, sorter key added; approval for category changes added
- **Amended:** 2026-12-02, key format added
- **Amended:** 2026-12-05, key prefixes settled ([ADR-0018](0018-product-name.md))

## Context

The engine is a server, so other programs on the same machine or network can reach it. It must refuse callers it does not know, record which agent made each change, and let one agent be cut off without affecting the others.

Agents are built on models of very different quality, and a model can ignore instructions. Limits therefore have to be enforced by the engine itself.

In normal use the owner acts through an agent: the owner states a wish in conversation and the agent sends the request with its own key. The engine cannot tell the owner's wish from an agent's own decision, so no protection may depend on identifying the owner.

Transaction descriptions are written by third parties and can mislead an agent that reads them. A misled agent may disclose whatever it is allowed to read, and a disclosure cannot be undone.

## Decision

1. **Every request carries a key.** The engine refuses a request without a valid key.
2. **Each agent has its own named key.** The name identifies the agent in the change journal, and a key can be removed without affecting other agents.
3. **The engine generates keys and stores only a one-way hash.** A key is shown once, when it is created. A key is a readable prefix that names the product and the kind of key, followed by 32 random bytes from the operating system written as text. The prefixes are `bagang_readonly_`, `bagang_sorter_`, and `bagang_full_`. The engine stores the SHA-256 hash of the key with its name and kind. It checks a request by hashing the key the request carries and looking that hash up.
4. **Keys are managed on the server only.** Creating and removing keys is done by a command run on the server. Agents are offered no operation for it. Both actions are journaled.
5. **A key is read-only, sorter, or full.** The kind is set when the key is created.
   - **Read-only:** every read operation. No changes.
   - **Sorter:** read the work queue and the categories and rules, and classify. Nothing else. It is meant for an agent that sorts transactions unattended.
   - **Full:** every operation available to agents.
6. **All full keys are equal.** There is no owner identity. A full key can undo any batch. Changes to the category list wait for the owner's approval: creating, renaming, and merging ([ADR-0009](0009-owner-approval-for-category-changes.md)).
7. **Existing decisions are protected by how operations are designed, not by identity.** Classification acts only on unclassified transactions, and changing an existing decision is a separate, explicit operation ([ADR-0004](0004-rule-based-classification.md)). Every change is journaled and can be undone ([ADR-0003](0003-change-journal-and-undo.md)).
8. **The engine server enforces all of this.** The check runs on every operation, for every client. A refused operation is recorded in the access log with the agent and the reason.

## Alternatives considered

- **No keys, or one shared password.** Any program that reaches the server could read the data, or the journal could not tell agents apart and one agent could not be cut off alone.
- **Three cumulative levels (read, classify, manage).** The split between classifying and managing restricts only actions that undo already reverses, and no demand for it was found. The sorter key is different: it limits reading, and a disclosure cannot be undone.
- **Read-only and full keys only.** An unattended sorting agent would hold a key that reads the whole history. Stripe's documentation, checked on 2026-12-01, recommends restricted keys for keys given to AI agents.
- **An owner identity with a passphrase and an approval list.** The owner acts through agents, so a separate owner path would rarely be used, and approving each of the owner's own corrections conflicts with the owner-effort goal.
- **Fine-grained permissions per operation.** More to configure and to get wrong than a single household needs.
- **A slow password hash, a checksum inside the key, or a separate key identifier.** The following was checked on 2026-12-02. NIST requires a slow, salted hash only for secrets shorter than 112 bits, and a key here holds 256 random bits; Gitea stores the SHA-256 hash of its tokens. GitHub adds a checksum to its tokens to serve its secret scanners, and the engine has none. A separate identifier protects a lookup made with the key itself, and the engine looks up the hash.
- **Short codes or a hyphen in the prefix.** The following was checked on 2026-12-05. GitHub separates the prefix of its tokens with an underscore because "An underscore is not a Base64 character" and it "will reliably select the whole token when you double click on it". Whole words match the names of the three kinds of key used everywhere else.

## Consequences

- The check is one lookup per request.
- A read-only or full key does not limit what an agent can read, so it does not prevent an agent from disclosing data it was given.
- A sorter key limits a disclosure to the transactions still waiting to be sorted. That is every transaction at the first import, and fewer as rules build up.
- A program running under the owner's account on the server machine can run the key commands and reach the database file. The engine does not defend against that.
- A hosted offering with several users needs real user identity. That work is deferred until such an offering is built.

## Open items

- The text form of the random bytes. It must contain no character that stops a double click from selecting the whole key.
