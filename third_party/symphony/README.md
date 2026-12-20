# OpenAI Symphony

The supplied archive contains version `0.0.3` of the Elixir reference implementation.
The upstream source is [OpenAI Symphony at be10a1b7](https://github.com/openai/symphony/tree/be10a1b79df723d6d7612b5651c8522704dafb2e).
Copyright 2025 OpenAI. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

The specification, workflow, Elixir agent instructions and runner, seven skill
documents, PR template and land watcher are unchanged copies from the supplied archive.

## Backmux Todo attribution

[Backmux Todo](../../docs/todo.md) draws on the [OpenAI Symphony specification](SPEC.md).
Backmux adapts the workflow and continuation prompts, seven agent skills and
pull request tools under the [Apache License 2.0](LICENSE).

Backmux implements its own issue tracker, event-driven scheduler, workspace
management and remote execution. It runs agents through the Agent Client
Protocol (ACP). The Backmux project is responsible for that implementation
and its behavior.

[The generator](../../scripts/symphony_prompts.py) adapts the prompts for
Backmux commands, skill paths and ACP settings. [The embedded Monty script](../../scripts/symphony_skills.py)
prepares the skills for each checkout.
