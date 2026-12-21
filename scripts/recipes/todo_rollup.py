# Built-in read-only Monty recipe: structured project Todo status rollup.
# Override per-project by placing .backmux/scripts/todo_rollup.py in the repo.
st = todo.status(limit=50)
by_state = {}
open_by_priority = {}
terminal = {"Done", "Closed", "closed", "Cancelled", "Canceled", "Duplicate", "wont-fix", "rejected"}
total = 0
after = None
has_more = False
for _ in range(20):
    if after is None:
        ls = todo.list(state="all", limit=50)
    else:
        ls = todo.list(state="all", limit=50, after=after)
    issues = ls.get("issues", [])
    total = total + len(issues)
    for item in issues:
        raw = item.get("state", "unknown")
        label = "Done" if raw in ("closed", "Closed") else raw
        by_state[label] = by_state.get(label, 0) + 1
        if raw not in terminal:
            prio = item.get("priority", "normal")
            open_by_priority[prio] = open_by_priority.get(prio, 0) + 1
    after = ls.get("next")
    if after is None:
        has_more = False
        break
    has_more = True
{
    "total": total,
    "has_more": has_more,
    "by_state": by_state,
    "open_by_priority": open_by_priority,
    "pending_proposals": by_state.get("proposed", 0),
    "human_review": by_state.get("Human Review", 0),
    "active_runs": len(st.get("running", [])),
    "supervisor_active": bool(st.get("supervisor", {}).get("active", False)),
}
