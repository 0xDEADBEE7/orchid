# Resource template

This directory is a clean baseline template for `./config/`, based on the declarative resources in `.test-config/`.

Copy it to create a local configuration tree:

```bash
cp -R docs/resources/config ./config
orchid --config ./config agent
```

## Contents

- `config.json` — root settings, including optional [trusted Bash setup](../../user-guide/configuration.md#trusted-setup-before-the-sandbox) and [read-only paths](../../user-guide/configuration.md#programs-on-path-and-read-only-files) for every agent.
- `agents/default.json` — a child using this agent sends a report that starts a turn on an idle parent.
- `agents/sub-agent.json` — sends a report with `--no-run` so an idle parent can stay idle.
- `hooks/` — both notification scripts require `jq` and executable permissions.
- `connections/codex.json` — Codex connection; run `orchid auth login codex` once.
- `prompts/default.md` — default system prompt.
- `ca-bundle.pem` (optional, not included) — extra CA certificates for HTTPS, e.g. behind a corporate TLS proxy; see [corporate networks](../../user-guide/providers.md#corporate-networks-ca-bundles-and-proxies).
- `env.bash` (optional, not included): shell setup that bash runs before each tool command and bash hook. See [shell setup](../../user-guide/configuration.md#shell-setup).

Add credentials separately with environment-backed references or `orchid auth login`. Runtime session data is created under `./config/sessions/` and should not be copied into this template.

Both agents start with `"workspace": []`. Use `--working-dir .` when creating a
session for the current project. Without this flag, Orchid grants access to
the config root. Additional [workspace directories](../../user-guide/configuration.md#workspace)
must exist when copying an agent.

If you already use a global `hooks/notify-parent.sh` in `config.json`,
remove that entry when switching to these [per-agent hooks](../../user-guide/hooks.md#reporting-to-a-parent).
Otherwise a child may send two messages and wake the parent.
For a local trial with the `echo` connection, see
[how to notify an idle parent](../../feat/session-children-and-workspaces/how-to-notify-an-idle-parent.md).
