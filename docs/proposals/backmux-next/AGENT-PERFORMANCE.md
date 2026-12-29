# Agent performance, coins and allocation

[Dispatch and decisions](README.md)

## P1 · Trace persona continuity and attribute work

Ask the active supervisor these questions and put the evidence on the ticket.

1. Are persona restoration, coin awards and the performance tracker in use on this installation? Show one real assignment, review, award and later return, or identify where the chain ends.
2. Does the supervisor use the data to make assignments today? Which models, providers and reasoning levels actually ran in the last pass? Is work already split across Google and OpenAI?
3. Did the previously reported supervisor identity problem (#186) prevent attribution, awards or cross-project updates? Distinguish pending work from completed transactions before retrying.

Keep each persona's identity and accomplishments across models. Join a task attempt to the persona, role, harness, actual provider, model/version, reasoning effort, task family and complexity, timestamps, retries, review findings, rework, outcome, and coin events with their reasons. Use the actual run or provider response for resolved model information. If a model changes, retain both intervals. Keep unavailable fields unknown. Show what prior work the returning persona can use.

**Verify** one persona on two models and two personas using one model. A replayed event must not award twice. A reviewer and implementer retain distinct contributions. Query by persona, by model within a task family and by assignment. Show sample sizes and missing observations. With little history, summarize observations and leave the winner undetermined.

## P2 · Measure burn and available quota

Extend Todo status, the usage view and MCP with recent tokens per minute per run, persona, provider, model and supervisor. Show input, output, cached and reasoning detail where supplied. Use reported totals without double-counting subsets. Keep provider window percentages, reset times, billed usage and context occupancy separate. Group agents sharing a quota pool before calculating its remaining capacity.

For cumulative counters, difference successive observations within one counter epoch. Count each increment once across retries, duplicate reports, host changes and reconnects. Keep a bounded time series so a completed run still contributes to the interval in which it worked. Split at genuine resets. When the first observation lacks a baseline, identify the unmeasured interval. Mark delayed or completion-only usage. Show how many active agents reported and the age of each sample.

**Rate calculation.** Sum observed token increments over one common elapsed wall-time window, then multiply by 60 and divide by elapsed seconds. Two agents each reporting 6,000 new tokens in the same minute yield 12,000 tokens/minute. Dividing by the sum of their runtimes would halve the displayed team rate. For an account window, use successive remaining percentages within a single reset epoch to show percentage points/hour. A single reading supports a remaining budget, not a burn measurement.

**Verify** overlapping agents, two counters from one session, a missing reporter, delayed provider data, a completed run, supervisor change and a quota reset. The user should be able to identify the largest active consumers and see whether reported coverage is complete.

## P3 · Match tasks to models and reasoning effort

Give the supervisor a practical starting policy while evidence accumulates. Use configured models from Google and OpenAI according to task demands, availability and remaining capacity. Use economical settings for routine inventory, documentation, isolated changes and repeatable checks. Spend higher reasoning effort on ambiguous architecture, timing and concurrency problems, difficult investigations and reviews that benefit from it. Preserve the persona and relevant work history when the backing model changes.

Record why each assignment was selected, any escalation, the actual model used and the result. Compare similar tasks by first-pass acceptance, verified defects, rework, time, token use and coin awards. Show sample size, difficulty and review role. Distinguish a difficult assignment from an inefficient one. Do not equate provider percentage points, token counts or coin totals across dissimilar units. Respect explicit operator selections.

**Verify** a mixed queue with both providers, a nearly depleted quota, unavailable usage, an explicit selection and an escalation after failed work. The operator can see the assignment rationale, change the decision and inspect the resulting quality and spend. Keep work moving as metrics mature.

## Starting points

The inspected revision provides [per-run counters and aggregated status](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/tasks/issues/todo/snapshot.rs#L94-L172), [harness review summaries](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/tasks/issues/todo/telemetry.rs#L267-L306), [capacity-aware selection](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/crates/backmux/src/api/tasks/issues/todo/pool.rs#L190-L249) and [usage reporting caveats](https://github.com/RchGrav/backmux/blob/f70c690ca5d185c844f1da9a0421614290fe00d4/docs/todo.md#L326-L332). The selection code uses a large fallback when remaining quota is unknown. Test its ranking against a provider reporting real capacity. Only the active installation can establish current coin use and dispatch behavior.
