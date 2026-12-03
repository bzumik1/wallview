# Agent cost: keeping Claude token use down

On 2026-12-02 at about 06:30 UTC the Claude usage limits ran out, and every scheduled agent run after that failed (two shared installs of main, five panel slots, the evening summary). This page is what we measured, what drives the cost, and the rules that keep it down without loosening the panel's safety. The rules agents follow are in `CLAUDE.md` ("The panel" and "Token budget"), the subagents in `.claude/agents/`, the settings in `.claude/settings.json`.

## What we measured (2026-12-01 to 2026-12-03)

`tools/agent-usage.py` reads the `usage` records of the Claude Code transcripts in `~/.claude/projects/` on the Mac (T3 Code threads write them too) and prices them at API list prices as a common yardstick. Anthropic does not publish how the subscription limits weigh cache reads and writes, so the dollars are relative, not a bill.

| USD per million tokens | input | cache read | cache write, 5 min | cache write, 1 h | output |
|---|---:|---:|---:|---:|---:|
| Fable 5.2 | 8 | 0.20 | 10 | 16 | 40 |
| Opus 5.5 | 4 | 0.20 | 5 | 8 | 20 |
| Sonnet 5.5 | 2 | 0.10 | 2.5 | 4 | 10 |

Prices from the Anthropic pricing page (platform.claude.com/docs/en/about-claude/pricing), 2026-12-03; Haiku 5.5 has a lower tier up to 100 k prompt tokens.

Three days, about 11 900 API calls, 4 150 M context tokens, about $2 110 at list price:

| Where the money went | USD | share |
|---|---:|---:|
| main threads: cache reads (history sent again every turn) | 410 | 19 % |
| main threads: cache writes | 146 | 7 % |
| main threads: output | 134 | 6 % |
| subagents: cache reads | 396 | 19 % |
| subagents: cache **lost** (expired cache, whole context written again; 237 calls) | 548 | 26 % |
| subagents: other cache writes | 187 | 9 % |
| subagents: output | 294 | 14 % |

By model: Opus 5.5 $1 607 (76 %), Fable 5.2 $506 (24 %, from only 1 255 calls), Sonnet nothing.

- **Subagents were two thirds of the cost.** 117 subagent runs; an Opus subagent made 75 calls on average, and many grew past 600 k because reviewers read whole files and stayed alive for several rounds.
- **Subagent caches expired.** Subagents use a five-minute prompt cache by default. A reviewer or helper that waited longer (for a build, a panel step, or the fix before its delta review) wrote its whole context again: about 220 of the 237 losses came after a gap of 5–60 minutes. That was a quarter of everything.
- **Contexts were huge.** Sessions run Opus 5.5 with a 1 M window; the long threads in `~/WallView` and `out/wt/*` grew up to about 967 k and compacted about seven times in three days. The main threads averaged 433 k tokens per call, 1 233 calls carried more than 600 k.
- **Fable costs twice Opus per token**, and was used for reviews Opus could do.
- **Parallelism burns the window.** The limits are per time window. With nine threads, their subagents and the scheduled tasks, the busiest hours of the night sent 430–570 M context tokens per hour, and the window was gone by 06:30 UTC.
- **Scheduled tasks resumed huge threads.** All eleven scheduled tasks of 2026-12-02 ran with `freshSession: false` inside a long thread, with prompts of 1–3 k characters; the 30-minute coordinator watch resumed the coordinator thread every half hour.

## Plan, by saving

Savings are rough shares of the total above. They overlap and do not add up; together they should cut the cost of the same work by about half.

| # | Measure | Estimated saving | Risk to panel safety | Where |
|---|---|---|---|---|
| 1 | Compaction at 200 k, fresh thread per task, handoff brief | 20–30 % | low: state lives in #7 and the brief; lock rules for compaction | settings, `CLAUDE.md` |
| 2 | One-hour cache for subagents | about 15 % | none | settings |
| 3 | Review loops: one reviewer, diffs not files, three rounds, delta reviews | 15–20 % | low: blockers on panel steps still stop the step | `CLAUDE.md`, agents |
| 4 | Fable only for the very risky list | 5–10 % | none: that list keeps Fable | `CLAUDE.md`, `risk-reviewer` |
| 5 | Sonnet `runner` for large routine output | 2–5 % (not measured) | none: it cannot reach the panel | `runner` |
| 6 | At most two working threads plus the coordinator | spreads the cost over the window | none: fewer threads compete for the panel | coordinator |
| 7 | Scheduled tasks: fresh session, short prompt, no agent polling | 3–5 %, and no lost night | none | `CLAUDE.md`, coordinator |
| 8 | Cheap coordination: #7 state board, comment digest | 2–4 % | none: the way back stays in #7 | `CLAUDE.md`, `tools/issue7-digest.sh` |
| 9 | Short tool output | 2–4 % | none | `CLAUDE.md` |
| 10 | Claude.ai connectors off in this project, stable `CLAUDE.md` | about 1 % | none | settings |

### 1. Small contexts

Every turn sends the whole history again, so a thread at 600 k costs six times one at 100 k for the same answer.
- `"autoCompactWindow": 200000` makes the main session compact at about 200 k instead of near the 1 M window; expect a compaction every few hours of work instead of almost never. `reviewer` and `risk-reviewer` compact at 150 k (frontmatter).
- **One task, one thread.** A thread ends when its PR merges or its issue closes, and the next task starts in a new thread.
- **Handoff brief**, at most about 40 lines, written into the issue or PR so every agent can read it: goal; branch, PR and CI; the panel (what is installed, any lock or reservation); promises made; what is ruled out; next step. A new thread reads the brief, `CLAUDE.md` and the files it needs.
- **Past about 150 k**, at a good stopping point, write the brief and continue fresh rather than letting compaction summarise. An agent cannot run `/context`; `tools/agent-usage.py --context` prints the context of the current session (by `CLAUDE_CODE_SESSION_ID`, from any directory); when it cannot tell, it says "unknown", which counts as above 120 k.
- **Compaction and the panel lock** (`CLAUDE.md`, "The panel"): take the lock only below about 120 k; after a compaction under the lock, re-read your `Start` and the lock status before the next command. The lock text and way back are in the #7 `Start`, so a summary cannot lose them.
- **Do not read other threads' transcripts.** Ask the thread for a short status, or read its PR and its #7 comments.

### 2. One-hour cache for subagents

`"subagentPromptCacheTtl": "1h"` makes subagent cache writes cost 2× instead of 1.25× the input price, but a subagent that waits up to an hour keeps its cache. At the measured mix that adds about $150 of write cost and removes most of the $548 of lost caches; it also covers ad-hoc general-purpose helpers, which is why it is a setting and not only frontmatter. On paid usage credits the setting still applies, so the 2× write rate is then billed for real. Check: `tools/agent-usage.py` column "1h wr" for subagents should go from 0 % to about 100 %, and "lost" should fall.

### 3. Review loops

The rule "experts review until no findings" stays; its size changes.
- **One reviewer per change** (`reviewer`, Opus 5.5); a second only when the change spans two domains one person would not cover (e.g. Home Assistant and embedded). At most 2–3 Opus subagents at a time per thread (Jakub, 2026-12-03). No fan-out of reviewers per domain and per round, and docs-only changes get the thread's own check.
- **Give the reviewer the diff and the questions, not the files.** The brief names the files and line ranges worth reading; the reviewer reads those ranges and answers with numbered findings only. After about 30 tool calls it reports what it has.
- **Delta reviews:** resume the same reviewer with `SendMessage` and the new diff within the hour, at most twice; otherwise start a fresh reviewer with the open findings and the fix diff.
- **At most three rounds.** After that, open findings outside the panel are the thread's call; an open blocker or should-fix on a step under the panel lock stops the step and goes to Jakub.

### 4. Fable only for the very risky list

The list is in `CLAUDE.md`, "The panel": Jakub's items of 2026-12-03, and a second group added by the reviewers of this plan (BCB, U-Boot environment, changes that could cut the only remote path) that counts as very risky until Jakub decides. `wallview-boot promote` of an image that passed its install and health trial is part of a routine install and gets `reviewer`. Everything else that is risky gets one `reviewer` (Opus) review and keeps its written way back.

### 5. Model per task

| Work | Model | How |
|---|---|---|
| running tests and builds, watching CI, reading saved logs, summaries, drafting #7 comments, resolving doc conflicts, docs, tests and tools that do not run on the panel | Sonnet 5.5 | `runner` agent, when the output is large or the calls are many |
| design, code that runs on the panel (init, agent, boot scripts, kernel), panel work, coordination, reviews | Opus 5.5 | thread model, `reviewer` agent |
| reviews and plans for the very risky list | Fable 5.2 | `risk-reviewer` agent |
| searching the repository | as built in | `Explore` agent |

The coordinator's proposal is adopted with three limits:
- The runner has only file tools and Bash, never connects to the panel, never commits, posts or schedules; the thread saves panel logs for it and decides what happens next.
- Code that runs on the panel stays on Opus, however simple; Sonnet writes only docs, tests and tools that do not.
- No Sonnet "first review": a low-risk change gets the thread's own check or one Opus review, not two.

A small job is cheaper inline: a new subagent starts with about 40 k tokens of context.

Setting the model: subagents by `model:` in `.claude/agents/*.md` (the Agent tool's `model` parameter overrides it); a thread by the model picker in T3 Code (`t3_thread_configure`) or `/model` in Claude Code. Do not switch the model in the middle of a thread; a switch starts a new cache. A thread that only watches or summarises can run on Sonnet entirely.

### 6. Parallel threads

At most two working threads plus the coordinator, only one of them doing panel work. The coordinator starts a thread only when one ends, and archives finished threads. Heavy builds stay one at a time in the VM.

### 7. Scheduled tasks

- **No agent polling.** A check every 30 minutes is a shell script that writes to a file (e.g. `out/coord/check.sh` from `launchd`); an agent reads the file when it starts.
- **One-shot tasks** for jobs that must run when nobody is active: a night test, a shared install of main, a summary. Each has `freshSession: true`, a short dedicated thread to bind to (not a working thread), and a prompt of at most five lines with the absolute path of its procedure file (e.g. `~/WallView/out/coord/tasks/<name>.md` written out in full, not in git) and "stop and report if the file is missing". The procedure is reviewed like a plan before it is scheduled; a panel procedure names its lock text and way back.
- If a task did not run, the next agent says so; it does not re-run the backlog.

### 8. Coordination

- **The body of #7 is the state board:** what is installed on the panel, the rollback location, reservations, which thread owns what, open promises. The coordinator keeps it under about 40 lines.
- **Comments** start with `Start`, `Done`, `Reservation`, `Merged`, `Note` or `Question → <thread or branch>:`, and stay short with details in the PR. `Start` and `Done` always carry the way back themselves.
- **Digest:** `tools/issue7-digest.sh [since] [pattern]` prints the first line of each comment of the last 48 hours (or since a time), optionally only those whose body matches a pattern such as your branch. Open in full only what concerns you: `gh api repos/bzumik1/wallview/issues/comments/<id> --jq .body`.
- **Thread-to-thread messages** are at most ten lines; no transcripts or long logs are relayed.

### 9. Tool output

- On the panel, filter there: `dmesg | grep -iE 'error|fail|warn' | tail -40`, `logread | tail -50`.
- Builds and tests: write to a file and read the end, `make … >build.log 2>&1; tail -40 build.log`; run long jobs in the background instead of watching them.
- CI: `gh run view <id> --log-failed | tail -80`. `gh` JSON: `--jq` with the needed fields.
- Files: `grep -n` first, then the line range.

### 10. Prompt prefix

- `CLAUDE.md`, memory and the tool list are in every request. Keep them short and stable: no state that changes during the day (state goes to #7), memory files hold rules and pointers, not logs.
- `"disableClaudeAiConnectors": true` removes the claude.ai connectors (mail, documents, other projects) from this project's sessions; WallView does not use them. The Home Assistant MCP servers are configured on the Mac, not as claude.ai connectors, and stay.

## Measuring

- `tools/agent-usage.py --since <date>` on the Mac: per transcript directory (one per worktree; `~/WallView` holds many sessions), per model, main vs subagents, by context size: calls, context, average context per call, output, share of one-hour cache writes, lost caches, list-price cost; plus the busiest hours and any unpriced model.
- `tools/agent-usage.py --context`: the context size of the current session, for the 120 k and 150 k rules.
- In an interactive Claude Code session: `/context` and `/usage`.
- The coordinator runs `tools/agent-usage.py --since <yesterday>` once a day and notes in #7 any thread averaging more than about 200 k per call, and any day above about $150 at list price.

## Outside the repository (the coordinator applies these)

1. Rewrite the body of #7 as the state board (section 8) before agents rely on it.
2. In a new thread, check that the agent types `runner`, `reviewer` and `risk-reviewer` are offered, and after a day that `tools/agent-usage.py` shows subagent "1h wr" near 100 % and main-thread averages near 200 k or less. If T3 Code does not load the project's `.claude/agents/` or `.claude/settings.json`, put the settings into the user settings on the Mac, and keep using the agent files as briefs (`CLAUDE.md`).
3. Memory `jakub-autonomy-review-loop.md`: replace the workflow paragraph with a pointer to `CLAUDE.md` "Token budget" (one reviewer, three rounds, delta reviews, Fable only for the very risky list); keep Jakub's quotes and the paragraph on irreversible steps.
4. Memory `jakub-panel-work-preferences.md`: mark the bullets "always Fable 5.2" and "domain experts in parallel, in rounds" as superseded by the 2026-12-03 decision.
5. Memory `wallview-coordinator-handoff.md`: cut to about 1.5 kB of durable facts (role, where state lives, rollback image path); the history goes to `out/coord/notes.md`.
6. T3 scheduled tasks: delete the eleven spent tasks of 2026-12-02 (ten failed one-shot tasks and the disabled watch `902d5cd6`). Recurring jobs (shared installs, summaries) follow section 7.
7. T3 threads: archive finished threads, keep at most two working threads, continue every remaining long thread fresh from a handoff brief, run a watch or summary thread on Sonnet.
8. `out/coord/check.sh`: run from `launchd` every 30 minutes into `out/coord/check.log` instead of from a scheduled agent.
9. User settings: `effortLevel: "xhigh"` has no effect on Opus 5.5, Sonnet 5.5, Haiku 5.5 or Fable 5.2 (they default to `medium`); nothing to change. The agents in `.claude/agents/` set their own effort.
10. Ask Jakub to decide on the second group of the very risky list in `CLAUDE.md` (BCB, U-Boot environment, changes that could cut the only remote path).

## What does not change

Cost rules never override: the panel lock and `Start` / `Done` in #7 with the way back; a review before every risky change and a written way back; the Fable review for the very risky list; Jakub's explicit yes for touch flashing and for writes that cannot be undone remotely.
