# ADR-0009: Owner approval for category changes

- **Status:** Accepted
- **Date:** 2026-12-01
- **Amended:** 2026-12-06, no key approves; approval only through the client's dialog or an owner command; twin requests, lapse, and change of kind added; an approved change is an owner batch whichever path approved it ([foundation audit](../audit/2026-12-06-foundation-audit.md))
- **Amended:** 2026-12-11, the owner's undo of an approved rename, merge, or change of kind, the request kept approved, and an approved creation not undone (issue [#18](https://github.com/quiet-node/bagang/issues/18))

## Context

Agents sort transactions into categories. An agent that also creates categories whenever one seems missing produces a list the owner did not design, such as "Coffee", "Cafes", and "Coffee shops" side by side, and the overview stops being useful. An agent that renames or merges categories on its own changes that list just as much. The owner wants to decide which categories exist and what they are called.

The engine cannot tell the owner from an agent on a request that carries a key ([ADR-0005](0005-agent-keys.md)). The approval must therefore reach the owner by a path the model does not answer, and it must not depend on a feature of one agent vendor, because the engine serves agents from any vendor. The owner prefers to approve in the conversation where the work is happening, not in a separate tool.

The Model Context Protocol, the engine's second interface, defines elicitation: a server can request information from the user through the client, and the user accepts, declines, or cancels. The following was checked on 2026-12-01. The protocol revision dated 2026-07-28 defines it. Claude Code, VS Code with GitHub Copilot (since release 1.102), Cursor (since release 1.5), and OpenAI Codex document support for it. The Gemini CLI documentation does not mention it. The Harness MCP Server uses elicitation to confirm every write operation. A study of approval in MCP servers and hosts (arXiv 2611.02527, November 2026) found that most servers that use elicitation proceed, or fall back to a flag the model can set, when the host cannot relay the question, and that 32 of 41 hosts and agent toolkits have no approval step by default.

## Decision

1. **Every change to the category list needs the owner's approval.** This covers creating, renaming, and merging categories, and changing the kind of a category. An agent's request is held and not applied. The change takes effect only after the request is approved. Agents sort; the owner owns the category list.
2. **Where the agent's client supports elicitation, the engine asks the owner itself.** The question appears in the same conversation, states the change, and offers accept and decline. Accept applies the change. Decline ends the request. Cancel leaves it waiting. A client is listed as supported for this path only after it has been seen to show the dialog itself. Under the protocol revision dated 2026-07-28 the answer comes back in a repeated tool call ([ADR-0012](0012-mcp-library.md)). The approval is therefore decided by the held request stored in the engine. State sent back by a client is never trusted to say which change was asked or approved.
3. **Elsewhere, the owner approves with an owner command.** Through the command-line tool, or through a client without elicitation, the engine answers that the request is waiting for the owner and gives its identifier. The owner lists, approves, or declines held requests with owner commands on the owner channel, the Unix socket that carries no key ([ADR-0010](0010-process-architecture.md) decision 6). These commands work for any held request, whatever the client. No key of any kind approves a category request.
4. **Unattended agents cannot change the category list.** A sorter key and a read-only key cannot request a change, and no key can approve one. A transaction that fits no category stays in the work queue until the owner is present. A category request has four states: waiting, approved, declined, and lapsed. When an elicitation question is cancelled or goes unanswered, the request stays waiting, and the owner can still approve or decline it by owner command until it lapses. A held request lapses after 7 days. Waiting for an answer in the client's dialog is not bounded by the request time limit ([ADR-0012](0012-mcp-library.md)); the held request waits, up to its 7 days. An agent can read which state its request is in.
5. **Everything is journaled.** The journal records the request, the key that sent it, and the approval or refusal with the path it came by. An approval through the client's dialog is recorded as "answered through the client". It is not proof that the owner answered. An approval by owner command is recorded as given by owner command. Either way the approval is the owner's act: the batch that applies the approved change has the owner as its actor, whichever path approved it ([ADR-0023](0023-data-model-and-money-rules.md) decision 8). An approved change can be undone only by an owner command. An agent key cannot undo it, because an undo that would change the category list is itself a category change. The owner undo command undoes an approved rename, merge, or change of kind; the request stays approved, so it never applies again, and history shows the undo batch against the batch that applied it. An approved creation is not undone, because a category is never removed: a category created by mistake is merged into another.
6. **Category names are unique.** The engine refuses a create or rename request whose name already exists, ignoring upper and lower case. The request is refused before it reaches the owner.
7. **Some requests are refused before they reach the owner.** A second request identical to one that is waiting is refused, and the answer gives the identifier of the waiting request. A create request without a kind is refused. A request to merge two categories of different kinds is refused. An approved merge re-points the rules and transactions of the merged category as journaled entries.

## Alternatives considered

- **Agents change categories freely.** Simple, and any mistake can be merged or undone, but the owner would be cleaning up instead of deciding.
- **Approval for new categories only.** Renaming and merging alter the list the owner designed in the same way, and one rule for all four is easier to remember.
- **A vendor-specific approval flag.** Claude Code lets a server mark a tool so that every call prompts the user. It works in one vendor's client only.
- **Approval by owner command only, with no dialog.** The engine could trust it fully, but the owner would have to leave the conversation for every request, even in clients that can ask in place.
- **The agent relays the owner's answer.** This was the first choice for decision 3: where the client had no dialog, the agent asked the owner in the conversation and sent the approval as an operation that only a full key could use. It was dropped because the same agent could request and approve, so a language model decided an authorization.
- **Approval on a separate device.** Auth0 offers this for agents through push, text message, or email. It needs a notification channel the engine does not have, and the human interface is outside version 1.
- **Category changes as server-only operations.** Agents could not even ask, so the owner would manage categories by hand.

## Consequences

- With elicitation, the approval comes from the client's own dialog and not from the model. It is trusted as far as the client is: a client that answered by itself would approve, so only clients seen to show the dialog are listed. An agent that sends its own MCP requests is such a client.
- No key approves. An agent that can send its own requests to the MCP path, for example from a terminal or from a sandbox that allows the local address, can declare the dialog feature and answer the question itself. The engine cannot tell such a client from a listed one, so an approval through the dialog is trusted only as far as the agent cannot speak MCP on its own. The setup rule in [ADR-0010](0010-process-architecture.md) decision 9 limits such agents to ones the owner supervises. An agent that can run programs under the owner's account can reach the owner channel and has the owner's power ([ADR-0010](0010-process-architecture.md)).
- The engine does not own the conversation window. Any question shown there is drawn by the agent's client. The design depends on an open protocol feature, not on one vendor, and it has a path for clients that lack the feature.
- The owner confirms once more even when the change was the owner's own instruction. Without a dialog, the owner leaves the conversation to type one owner command. These changes are rare.
- The first-time experience differs by client: a dialog in some, an owner command in others.

## Open items

- Elicitation support in Claude Desktop, for which no official statement was found on 2026-12-01.
