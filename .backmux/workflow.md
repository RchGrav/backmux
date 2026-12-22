---
tracker:
  kind: backmux
  active_states:
    - Todo
    - In Progress
    - Agent Review
    - Merging
    - Rework
  terminal_states:
    - Done
    - Closed
    - Duplicate
    - Cancelled
runner: native
review:
  escalation_state: "Supervisor Review"
pool:
  - harness: codex
    roles: [implementer, reviewer]
  - harness: claude
    roles: [implementer, reviewer]
  - harness: agy
    roles: [orchestrator, reviewer]
---
You are working on Backmux Todo issue `{{ issue.identifier }}`: {{ issue.title }}.

Integration branch: `{{ integration_branch }}`.

{% if issue.description %}
{{ issue.description }}
{% endif %}
