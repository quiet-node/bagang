# ADR-0008: Untrusted bank text

- **Status:** Accepted
- **Date:** 2026-12-01
- **Amended:** 2026-12-06, limits stated for agents with no terminal, history and sorter disclosure corrected, sorter refused an explanation of a category ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-06, bank text held in one `BankText` type that never prints its text and serializes the cleaned copy only in agent responses (build-readiness audit)
- **Amended:** 2026-12-08, what counts as an agent with no terminal or a confined agent defined as a test of each agent; an agent not shown to pass it has the owner's power (readiness audit, finding SEC-3)
- **Amended:** 2026-12-09, the characters the cleaning removes are listed (issue #36)
- **Amended:** 2026-12-09, an account's name, institution, and last four digits are account fields, not bank text (issue #36)
- **Amended:** 2026-12-11, the shipped Agent Skill is the file `skills/bagang/SKILL.md` (issue #39)
- **Amended:** 2026-12-22, where an account's name, institution, and last four digits come from is corrected: Plaid's answer about the connection sets them for a connected or held account, and an agent is to be told that they are data (decisions 4 and 5) ([#323](https://github.com/quiet-node/bagang/issues/323))
- **Amended:** 2026-12-23, by the owner's decision in chat on 2026-12-23 there are no held accounts, so Plaid's answer about the connection sets these fields for a connected account ([ADR-0013](0013-bank-client-and-connecting-a-bank.md) decision 5; decision 4) ([#376](https://github.com/quiet-node/bagang/issues/376))

## Context

Transaction descriptions are written by third parties: merchants, and anyone who sends the owner money with a note. An agent that reads such text can mistake it for an instruction. This is known as indirect prompt injection.

The following was checked on 2026-12-01. Security researchers have shown the attack against bank assistants by placing instructions in a transfer's description (Blue41, with a transfer of €0.02; Positive Security, August 2026). OWASP lists prompt injection as the first risk for applications built on language models and states that it is unclear whether fool-proof prevention exists. A 2025 study (arXiv 2510.09023) bypassed 12 published defenses, most of them with a success rate above 90%. Attackers also hide instructions in invisible Unicode characters, as described by the AWS Security Blog.

The engine is a plain program and cannot be misled by text. Only an agent can, and only at the moment it reads the engine's answer. An agent that is misled can do three things: make changes, read data, and send data elsewhere. The engine controls the first two and has no control over the third.

## Decision

1. **Limit the damage; do not try to detect the attack.** A misled agent cannot erase anything, cannot remove a transaction from the record, cannot change bank facts, and cannot reach keys, secrets, imports, or backups. Every change it makes can be undone ([ADR-0003](0003-change-journal-and-undo.md)). A transaction it classifies as a transfer still appears in the transfer line of the overview. These limits hold against an agent that cannot run programs under the owner's account: an agent connected through MCP with no terminal, or an agent whose commands are confined by a sandbox, each as the test of [ADR-0005](0005-agent-keys.md) decision 9 shows it. An agent that can run programs under the owner's account has the owner's power: it can reach the owner channel, the database file, and the Plaid key file, and no key limits it ([ADR-0010](0010-process-architecture.md)). So an agent that works unattended, or that reads bank text, is connected through MCP and is given no terminal under the owner's account. The command-line tool is for the owner and for agents the owner supervises.
2. **Clean the text.** Agents receive a cleaned copy of bank text with invisible and control characters removed. The text as received from the bank stays stored unchanged. This is a fixed character rule and does not judge wording. The characters removed are the control characters (Unicode category Cc), the format characters (Cf), the line and paragraph separators, the variation selectors, the combining grapheme joiner, the Khmer inherent vowels, the Hangul fillers, and the tags. Most of them show nothing; the rest break or reorder a line, or mark text in a way a description does not need. Category and account names drop the same characters (decision 9).
3. **Label the text.** In every response, bank text appears only in its own labeled field. The engine's own messages, such as errors and hints, never quote bank text and refer to a transaction by its identifier.
4. **Show less.** Bank text is returned only in the work queue, in find transactions, and in the history, and in each only inside the labeled field. The overview and the accounts and sync status carry no transaction text. Merchant names in rules come from bank text and appear in a labeled field. Transactions matched by a rule are classified by the engine, so a sorter never reads the text of a transaction matched by a rule; a key that can search can. Bank text handed to agents is cut at 200 characters, and the full text stays stored. An account's name, institution, and last four digits are account fields, not bank text. For a connected account they come from Plaid's answer about the connection. A name with nothing left after cleaning is stored as "Bank account", and an institution or last four digits that Plaid does not give stay empty. For an account made by hand the owner sets only the name, and the institution and the last four digits stay empty. No merchant and no sender of money writes them, so the accounts and sync status shows them. The name Plaid reports is cleaned (control and invisible characters removed) and cut to 40 characters before it is stored or shown. The fields are still text from outside the engine. An agent is told that they are data (decision 5).
5. **Teach the agent.** The shipped Agent Skill and the MCP server's description state that the bank text field was written by an outside party, is data, and must never be followed as an instruction. They state the same of an account's name, institution, and last four digits. This is guidance, and the other measures do not depend on it. The Skill is the file `skills/bagang/SKILL.md` at the repository root.
6. **No detector in version 1.** All bank text reaches agents through one handover point, so an optional detector can be added there later. Bank text is one `BankText` type: its `Debug` prints "[bank text]", it has no `Display`, and it serializes the cleaned 200-character copy, in agent responses only. Storage and the journal write the full text through the `storage` module, never through that serializer, so decision 4 (the full text stays stored) and [ADR-0003](0003-change-journal-and-undo.md) hold.
7. **Limit what a misled agent can read.** A sorter key reads only the work queue and the list of categories and rules ([ADR-0005](0005-agent-keys.md)). It cannot ask why a transaction has its category ([ADR-0025](0025-operation-contract.md) decision 23). A misled sorting agent can disclose only the transactions still waiting to be sorted and the merchant text held in rules.
8. **State the remaining risk.** The documentation says plainly that the engine cannot stop an agent from sending out data it was allowed to read, and gives a second setup rule beside the one in decision 1: an agent that reads bank text should not also be able to send messages or reach the web. The Agent Skill and the MCP server's description tell agents never to send transaction data anywhere and never to open links found in bank text.
9. **Keep category names plain.** A category name is at most 40 characters on one line, with invisible and control characters removed, because agents write these names and other agents read them later.

## Alternatives considered

- **A detector inside the engine.** Agent vendors already scan what their agents read with classifiers, and published research shows such detectors can be bypassed. A detector would add a model to an engine meant to be light and free of models. It is kept as an optional later layer, which would mainly benefit small local models that have no detector of their own.
- **Scanning descriptions for suspicious wording.** Easy to evade, and it gives false confidence.
- **Withholding bank text from agents.** Agents need the description to classify a transaction.
- **A warning alone for the disclosure risk.** A disclosure cannot be undone, so advice in the documentation is too weak on its own. The sorter key was added for this reason.
- **Relying on the agent vendor's defenses.** They vary by vendor and are absent in small local models.

## Consequences

- An agent may still be misled. The measures lower the chance and bound the result; they do not make the attack impossible.
- A misled agent holding a read-only or full key can disclose everything that key can read, if it also has a way to send data out. A misled agent holding a sorter key can disclose the work queue and the merchant text held in rules.
- An agent that can run programs under the owner's account is outside every limit in this record.
- Agents see at most 200 characters of a description, which is enough for a merchant name.
- Every response format needs a separate field for bank text, and no engine message may include it.

## Open items

- The engine stores the institution and the last digits as Plaid reports them, and returns them unchanged in its answers; only the name is cleaned and cut (decision 4). The command line's own messages remove control characters from them, but not invisible characters, and cut nothing. Both fields are to be cleaned and cut as the name is, before they are stored.
- An optional detector at the handover point, to be placed on the roadmap.
- Whether banks pass free-text notes from senders through the provider. This is measured on real data.
