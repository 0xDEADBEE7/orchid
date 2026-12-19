# Resource template

This directory is a clean baseline template for `./config/`, based on the declarative resources in `.test-config/`.

Copy it to create a local configuration tree:

```bash
cp -R docs/resources/config ./config
orchid --config ./config agent
```

## Contents

- `config.json` — root settings.
- `agents/default.json` — the default agent: prompt, connection, tools, token cap, optional hooks.
- `connections/codex.json` — Codex connection; run `orchid auth login codex` once.
- `prompts/default.md` — default system prompt.
- `ca-bundle.pem` (optional, not included) — extra CA certificates for HTTPS, e.g. behind a corporate TLS proxy; see [corporate networks](../../user-guide/providers.md#corporate-networks-ca-bundles-and-proxies).
- `env.bash` (optional, not included): shell setup that bash runs before each tool command and bash hook. See [shell setup](../../user-guide/configuration.md#shell-setup).

Add credentials separately with environment-backed references or `orchid auth login`. Runtime session data is created under `./config/sessions/` and should not be copied into this template.

See the [configuration guide](../../user-guide/configuration.md) for schemas and [hooks](../../user-guide/hooks.md) for the notify-parent hook.
