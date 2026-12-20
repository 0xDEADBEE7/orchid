# Other ways to reduce remote token usage

These are rough estimates, not measured savings.

| Idea | Approach | Expected impact |
|---|---|---|
| Context resolution | Compression | High |
| Rolling summarisation | Compression | High |
| Blurring | Compression | High |
| Diff-only file reads | Compression | Medium |
| Multi-stage model routing | Compression | Medium |
| Local retrieval from history | Local processing | High |
| Local background model | Local processing | Medium-high |

## Related

- [Measuring token costs per session](measurement.md)
- [Reducing token usage](index.md)
