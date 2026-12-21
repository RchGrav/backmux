# Built-in read-only Monty recipe: discover available native agents,
# saved named profiles, and activated account / Vault key sources.
# Override per-project by placing .backmux/scripts/agent_discover.py in the repo.
harnesses = agent.harnesses()
profiles = agent.profiles()
creds = credentials.list()
vault_names = creds.get("names", []) if isinstance(creds, dict) else []
installed = [a for a in harnesses.get("registry", []) if a.get("availability") == "installed"]
{
    "installed_count": len(installed),
    "installed": installed,
    "builtins": harnesses.get("builtins", []),
    "profiles": profiles.get("profiles", []) if isinstance(profiles, dict) else [],
    "accounts": profiles.get("accounts", []) if isinstance(profiles, dict) else [],
    "vault_keys": vault_names,
}
