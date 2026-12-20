# Measuring token costs per session

```bash
orchid get "$ID" | jq '.metadata.token_usage'
```

Compare counters before and after the same task with each proposed change.

| Counter | What to compare |
|---|---|
| `marginal_input` | Input to the latest reply request |
| `cumulative_input` | Total input, including summary calls |
| `cumulative_output` | Total generated tokens, including summary calls |

Apply the provider's input, cached input and output rates separately when
estimating cost. Local inference uses CPU and memory but no remote tokens.

## Related

- [Counting tokens after compaction](../feat/auto-compact/counting-tokens-after-compaction.md)
- [Reducing token usage](index.md)
