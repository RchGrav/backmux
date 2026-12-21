# Built-in Monty recipe hook invoked by the [Custom] button in Ctrl-Space A.
# Override per-project by placing .backmux/scripts/agent_custom.py in the repo.
profiles = agent.profiles()
harnesses = agent.harnesses()
{
    "ok": True,
    "hint": "Override .backmux/scripts/agent_custom.py to customize agent discovery or launch templates.",
    "profile_count": len(profiles.get("profiles", [])) if isinstance(profiles, dict) else 0,
    "harness_count": len(harnesses.get("builtins", [])),
}
