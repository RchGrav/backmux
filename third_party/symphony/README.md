# OpenAI Symphony

The upstream source is [OpenAI Symphony at be10a1b7](https://github.com/openai/symphony/tree/be10a1b79df723d6d7612b5651c8522704dafb2e).
Copyright 2025 OpenAI. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

The specification, workflow, Elixir agent instructions and runner, seven skill
documents, PR template and land watcher are unchanged copies from the supplied archive.

[The generator](../../scripts/symphony_prompts.py) derives the Backmux workflow
and continuation prompt. [The embedded Monty script](../../scripts/symphony_skills.py)
adapts the skills at runtime. Backmux uses local issues, hook-created workspaces and
ACP agents. The original workflow publishes a PR and waits for human review before landing.
See [Todo](../../docs/todo.md) for the supported settings and update procedure.
