# Providers

Run `orchid auth add` in a terminal for a guided setup:

1. pick a provider: OpenAI, ChatGPT subscription (Codex sign-in), Anthropic
   Claude (API key), OpenRouter, Groq, Together, LM Studio, Ollama, Azure
   OpenAI, or a custom OpenAI-compatible endpoint (company gateway, LiteLLM,
   vLLM, ...);
2. name the connection and confirm or change the base URL;
3. give the environment variable holding your API key. If it isn't set, you
   can paste the key instead (input hidden); it is stored in
   `auth/<name>.key`, readable only by you;
4. choose a model (the endpoint's model list is shown when it offers one) and,
   for custom endpoints and Azure, any extra headers;
5. decide whether the default agent should use it. A test request follows.

The ChatGPT subscription option opens a browser to sign in and stores the login
in `auth/tokens/<name>.json`. Claude Pro/Max subscriptions can't be used:
Anthropic only allows them in its own apps (claude.ai, Claude Code), so use an
Anthropic API key, or run Claude Code itself.

Every prompt has a flag, so scripts can run the same command without a terminal:

```bash
orchid auth add [NAME | --name NAME] [--provider P] [--base-url URL] [--model MODEL] [--key-env VAR] [--header KEY=VALUE]... [--default]
orchid auth test <name>      # send one test request through an existing connection
orchid auth list             # connections and Codex logins
orchid auth login <name>     # sign in again with a ChatGPT subscription
```

Providers (`--provider`): `openai`, `codex`, `anthropic`, `openrouter`, `groq`,
`together`, `lmstudio`, `ollama`, `azure`, `custom` (the default without a
terminal). A provider's key variable is only suggested for its own base URL.
Keys are never written to connection files: `"api_key"` holds `env.NAME` (the
variable must be set wherever `orchid send` runs) or `file.PATH`. Header values
may also be `env.NAME` or `file.PATH`.

| Provider | `--base-url` | `--key-env` |
|---|---|---|
| OpenAI | `https://api.openai.com/v1` | `OPENAI_API_KEY` |
| Anthropic (OpenAI-compatible endpoint) | `https://api.anthropic.com/v1` | `ANTHROPIC_API_KEY` |
| OpenRouter | `https://openrouter.ai/api/v1` | `OPENROUTER_API_KEY` |
| Groq | `https://api.groq.com/openai/v1` | `GROQ_API_KEY` |
| Together | `https://api.together.ai/v1` | `TOGETHER_API_KEY` |
| LM Studio | `http://localhost:1234/v1` | — |
| Ollama | `http://localhost:11434/v1` | — |
| Azure OpenAI (v1 API) | `https://<resource>.openai.azure.com/openai/v1` | `AZURE_OPENAI_API_KEY` (sent as the `api-key` header) |
| Company gateway (Portkey, LiteLLM, …) | the gateway's OpenAI-compatible URL | as required, plus `--header` for gateway headers |

For OpenAI-compatible clients, a base path ending in `/v1` gets
`/chat/completions` appended; other base paths get `/v1/chat/completions`.
Codex appends `/responses`. Full endpoint paths ending in the client's expected
endpoint (with an optional trailing slash) are used as given. Query strings
are preserved, and appended paths go before the query string.

Without `--model`, `orchid auth add` looks for models at the same API root.
For example, both `/v1?tenant=blue` and `/v1/chat/completions?tenant=blue`
use `/v1/models?tenant=blue` for discovery.

A full `/responses`, `/chat/completions`, or `/messages` endpoint belonging to
a different API is rejected as a configuration error. Setting the URL does not
switch request formats: the OpenAI-compatible client uses Chat Completions;
Codex uses Responses.

Example for a gateway that needs its own headers:

```bash
orchid auth add work --base-url https://gateway.example.com/v1 --model claude-sonnet \
  --key-env GATEWAY_KEY --header x-portkey-provider=anthropic --header x-team=platform
```

Request parameters (e.g. `"temperature"`, `"reasoning_effort"`) go in the
connection's `"params"` and are merged into every request body.

Orchid waits for `[DONE]` in Chat Completions streams. Codex accepts
`response.completed` or `[DONE]`. If the connection closes early, Orchid
discards the partial reply and retries the request without running its tools.
An explicit truncation or content filter stops the turn. A connection test
also requires a nonblank text reply.

Tool-call arguments may arrive as a JSON string (the standard), as an object,
or JSON-encoded twice, as some gateways send them. Each becomes the same object
in the session and in hooks, and is sent back to the provider in the standard
form. Other arguments that arrive as a string but don't decode to a JSON
object reach the model as a tool error it can correct.

## Corporate networks: CA bundles and proxies

orchid checks HTTPS certificates against its built-in roots (the Mozilla set,
not the operating system's trust store). If your network inspects TLS with a
private CA, save that CA's certificates as a PEM file. The first of these that
exists is used:

1. the file named by `ORCHID_CA_BUNDLE`, if set and not empty (it must be an
   absolute path);
2. `<config root>/ca-bundle.pem`;
3. `~/.config/orchid/ca-bundle.pem`.

Its certificates are added to the built-in roots, never replace them, and
apply to provider requests, Codex sign-in and token refresh, and the model list
in `orchid auth add`. It is a configuration error, naming the file, if
`ORCHID_CA_BUNDLE` is relative or points to a missing file, or the bundle in
use can't be read or holds an invalid certificate. That error stops every
connection except `echo`, plain `http://` ones included, until the file is
fixed or removed. The `fs_edit` tool can't write any of the three locations.
Bash commands run with the worker's permissions and can change any bundle
the worker can write. Protect trusted bundles with operating system
permissions or omit [Bash access](configuration.md#workspace).

Proxies come from `HTTP_PROXY`, `HTTPS_PROXY` and `ALL_PROXY` (upper or lower
case); `ALL_PROXY`, when set, takes precedence over the other two. On macOS,
when none of them names a usable proxy, the system's HTTP and HTTPS proxy
settings apply (but not their bypass list). `NO_PROXY` lists hosts that skip
the proxy, whichever source it came from.
`localhost` is proxied too, so with a proxy set, local providers (LM Studio,
Ollama) need `NO_PROXY=localhost,127.0.0.1`. SOCKS proxies (`socks5://`) are
not supported; such a setting is ignored.
