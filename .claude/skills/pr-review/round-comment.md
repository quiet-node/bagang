# Round comment

"Each round is recorded as one comment on the pull request. The comment names the full hash of the head commit it reviewed, and states each agent that ran with its exact model ID and the tokens it used, each finding with its grade and the verifier's verdict, the command or quoted line behind each verdict, each contest and its result, what was fixed with the command that showed each fix's test failing before it, and each ticket drafted for a defect the pull request does not own. It is short: one line for each finding, and no prose beyond that." (ADR-0027 decision 7)

The lead fills the template, writes it to a file outside the repository, and posts it with `gh pr comment <n> --repo quiet-node/bagang --body-file <file>`. The first line stays `## Review round <number>`: step 4 of [SKILL.md](SKILL.md) counts rounds by that heading.

- Each line is at most 2 short sentences, plus its evidence. No praise, no recap, no em dash or en dash.
- Agents: one line each, with the exact model ID and the tokens from step 7 or step 8 of [SKILL.md](SKILL.md). The security check's line gives the tokens of each model in its `.modelUsage`.
- Every finding of every agent is listed once, under the heading of the verifier's verdict, with the command it ran or the line it quoted. None is dropped.
- Fixed: in round 1, `Nothing: round 1.` In every later round, a redesign round included, each commit of `git rev-list --parents --format='%s' <previous round's head>..<head> ^<base>` with the defect it fixes and the verifier's before-the-fix run; a commit with two parents, one on the default branch, is listed as a merge of the default branch. For a pull request that closes a milestone ticket, name each commit after the trial that changes behavior the owner tried.

## Template

```markdown
## Review round <number>

Commit: `<head, all 40 characters>`. Class: <classes>. Scope: <the whole change | the fix commits since `<since>`>.

### Agents
- <lens> (`/code-review high <n>`): `<model ID>`, <tokens> tokens.
- Breaker: `<model ID>`, <tokens> tokens. <or: Not on the panel: not test first.>
- Security check (`/security-review`, run in a session at the head): `<model ID>`, <tokens> tokens. Ran because <the listed path, or the ticket's line>. <or: Not run: no listed path, and neither the ticket nor the catch-all names the change sensitive for security.>
- Verifier: `<model ID>`, <tokens> tokens.

### Defects this pull request owns (<count>)
- `<path>:<line>`: <failure>. <Introduced | Made reachable | Made worse>. Shown by: `<command>` fails at the head. Fix: <fix>.

### Defects that predate the change (<count>)
- `<path>:<line>`: <failure>. Shown on the default branch by: `<command>`. Ticket: <link, or "drafted below">.

### Waiting on the owner (<count>)
An owned defect whose fix needs a product choice of the owner is listed here only.
- `<path>:<line>`: <failure>. <Product choice: the ticket asks for it, but money is wrong or uncounted, or the owner has no step back. | Open: <why it could not be run>.>

### Refuted (<count>)
- **<defect | suggestion>** `<path>:<line>`: <finding>. Refuted by: <the run at the head and the step where it reaches the claimed state | the quoted record line>.

### Suggestions (<count>)
- `<path>:<line>`: <suggestion>. Verifier: <suggestion, no behavior claimed | confirmed as a suggestion>, shown by <the command or quoted line>.

### Contests (<count>)
- <finding>: <upheld | rejected | not heard: a second contest>. Shown by: <the command or quoted line>.

### Fixed
- `<commit hash>` <subject>: <defect it fixes>. Test failed before the fix: `<command>` at `<commit before the fix>`. <or: Exempt: <flaky, rerun under load | text, the line it changed, and the test that pins any behavior it states>.> <or: Fix not shown: the test <passed | did not compile> before the fix, so the defect stays under the defects this pull request owns.>

### Tickets drafted
- **<title>**. <one or two sentences: the failure, where, and how to show it>. <Label: money-loss, when it is a money or count defect.>
- When the security check ran because a new module holds input from outside the engine: **Add `<path>` to the security path list of classes.md**, a harness ticket.

### Result
<one of:>
**Clean.**
**Waiting on the owner.** The items above wait on the owner's decision, and the drafted tickets on the owner filing them.
**Not clean.** The author fixes each defect this pull request owns, each with its failing test committed first; round <number + 1> reads the fix.
**Split or redesign.** A defect this pull request owns is still open after round 3 (ADR-0027 decision 6).
```

Write `None.` under a heading that has nothing.

## The author's contest

The author posts one comment per contested defect, from a file, before the next round. A defect is contested once.

```markdown
## Contest of round <number>: <path>:<line>

<the test that passes at the head and reaches the claimed state, with the command that runs it | the quoted record line, with its link>
```

## The owner's decision

When the owner decides an item that a round sent to the owner, whatever that round's result, the lead records it in its own comment, from a file, with this first line:

```markdown
## After round <number>

The owner's decision, given on <date>: <in the owner's words, with a link>.

- <item>: <decision, or the link to the ticket the owner filed>.
```
