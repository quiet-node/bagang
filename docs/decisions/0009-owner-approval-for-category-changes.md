# ADR-0009: Owner approval for category changes

- **Status:** Accepted
- **Date:** 2026-12-01

## Context

Agents sort transactions into categories. An agent that also creates categories whenever one seems missing produces a list the owner did not design, such as "Coffee", "Cafes", and "Coffee shops" side by side, and the overview stops being useful. An agent that renames or merges categories on its own changes that list just as much. The owner wants to decide which categories exist and what they are called.

The engine cannot tell the owner from an agent on a request that carries a key ([ADR-0005](0005-agent-keys.md)). The approval must therefore reach the owner by a path the model does not answer, and it must not depend on a feature of one agent vendor, because the engine serves agents from any vendor. The owner also expects to approve in the conversation where the work is happening, not in a separate tool.

The Model Context Protocol, the engine's second interface, defines elicitation: a server can request information from the user through the client, and the user accepts, declines, or cancels. The following was checked on 2026-12-01. The protocol revision dated 2026-07-28 defines it. Claude Code, VS Code with GitHub Copilot (since release 1.102), Cursor (since release 1.5), and OpenAI Codex document support for it. The Gemini CLI documentation does not mention it. The Harness MCP Server uses elicitation to confirm every write operation. A study of approval in MCP servers and hosts (arXiv 2611.02527, November 2026) found that most servers that use elicitation proceed, or fall back to a flag the model can set, when the host cannot relay the question, and that 32 of 41 hosts and agent toolkits have no approval step by default.

## Decision

1. **Every change to the category list needs the owner's approval.** This covers creating, renaming, and merging categories. An agent's request is held and not applied. The change takes effect only after the request is approved. Agents sort; the owner owns the category list.
2. **Where the agent's client supports elicitation, the engine asks the owner itself.** The question appears in the same conversation, states the change, and offers accept and decline. Accept applies the change. Decline or cancel does not.
3. **Elsewhere, the agent relays the owner's answer.** Through the command-line tool, or through a client without elicitation, the engine answers that the request is waiting for the owner and that the agent must ask. The agent asks in the conversation and sends the approval as a separate operation. Only a full key can send it.
4. **Unattended agents cannot change the category list.** A sorter key and a read-only key can neither request nor approve a change. A transaction that fits no category stays in the work queue until the owner is present. When an elicitation question goes unanswered, the request is not approved.
5. **Everything is journaled.** The journal records the request, the approval or refusal, the key that sent each, and whether the approval came from the engine's own question or was relayed by an agent. An approved change can be undone like any other change.
6. **Category names are unique.** The engine refuses a create or rename request whose name already exists, ignoring upper and lower case. The request is refused before it reaches the owner.

## Alternatives considered

- **Agents change categories freely.** Simple, and any mistake can be merged or undone, but the owner would be cleaning up instead of deciding.
- **Approval for new categories only.** Renaming and merging alter the list the owner designed in the same way, and one rule for all three is easier to remember.
- **A vendor-specific approval flag.** Claude Code lets a server mark a tool so that every call prompts the user. It works in one vendor's client only.
- **Approval by a command typed on the server.** The engine could trust it fully, but the owner would have to leave the conversation, find the request, and type a command.
- **Approval on a separate device.** Auth0 offers this for agents through push, text message, or email. It needs a notification channel the engine does not have, and the human interface is outside version 1.
- **Category changes as server-only operations.** Agents could not even ask, so the owner would manage categories by hand.

## Consequences

- With elicitation, the approval comes from the client's own dialog and not from the model.
- With the relayed path, the engine cannot prove that the owner agreed. An agent that ignores its instructions could approve its own request. The journal shows it, and the change can be undone. The relayed path slows a careless agent and does not stop a misled one.
- The engine does not own the conversation window. Any question shown there is drawn by the agent's client. The design depends on an open protocol feature, not on one vendor, and it has a path for clients that lack the feature.
- The owner confirms once more even when the rename or merge was the owner's own instruction. These changes are rare.
- The first-time experience differs by client: a dialog in some, a question written by the agent in others.

## Open items

- How long a held request waits before it lapses.
- Elicitation support in Claude Desktop, for which no official statement was found on 2026-12-01.
