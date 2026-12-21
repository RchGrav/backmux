# Built-in read-only Monty recipe: build a multi-angle pivot plan
# (by_harness OR by_model) filtered strictly to activated accounts or Vault keys.
# Override per-project by placing .backmux/scripts/agent_plan.py in the repo.
harnesses = agent.harnesses()
profiles = agent.profiles()
accounts = profiles.get("accounts", []) if isinstance(profiles, dict) else []
creds = credentials.list()
vault_names = set(creds.get("names", [])) if isinstance(creds, dict) else set()
acct_by_harness = {}
for acc in accounts:
    hid = acc.get("harness", "")
    if hid:
        acct_by_harness.setdefault(hid, []).append(acc)

by_harness = []
by_model = {}
for b in harnesses.get("builtins", []):
    hid = b.get("id", "")
    access = acct_by_harness.get(hid, [])
    if not access:
        continue
    models = b.get("models", [])
    by_harness.append({
        "harness": hid,
        "bin": b.get("bin", hid),
        "models": models,
        "access": access,
    })
    for m in models:
        by_model.setdefault(m, []).append({
            "harness": hid,
            "access": access,
        })

{
    "by_harness": by_harness,
    "by_model": by_model,
    "vault_count": len(vault_names),
}
