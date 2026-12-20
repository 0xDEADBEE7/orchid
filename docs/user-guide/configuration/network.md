# Corporate CA bundles and proxies

Orchid trusts Mozilla roots, not the operating system's certificate store.
For private CAs, add a PEM file. Orchid uses the first available source:

1. `ORCHID_CA_BUNDLE` (nonempty, absolute path required)
2. `<config root>/ca-bundle.pem`
3. `~/.config/orchid/ca-bundle.pem`

The bundle extends the built-in roots for provider requests, Codex sign-in,
token refresh and the `orchid auth add` model list.

A relative or missing `ORCHID_CA_BUNDLE` target, unreadable bundle or invalid
certificate stops every connection except `echo`, even plain HTTP. Fix or
remove the offending setting or file. `fs_edit` cannot write these paths.
Protect them with OS permissions or omit Bash access.

## Proxy selection

- `ALL_PROXY` overrides `HTTP_PROXY` and `HTTPS_PROXY`. Lowercase names also work.
- Without a usable proxy variable, macOS uses system HTTP and HTTPS proxies but not their bypass list.
- Orchid ignores SOCKS proxies (`socks5://`).
- `NO_PROXY` bypasses either source. Localhost is proxied by default when a proxy is set.

For LM Studio or Ollama on the same host:

```bash
export NO_PROXY=localhost,127.0.0.1
```

## Related

- [Provider setup](../providers.md)
- [Session workspaces](workspace.md)
