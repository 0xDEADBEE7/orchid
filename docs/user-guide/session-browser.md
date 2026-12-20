# Session browser

## Browse by activity

Run `orchid list` asynchronously when the browser opens. It now returns up to
100 sessions, newest first, rather than every session oldest first. Creation
and turn completion count as activity; renaming does not.

```json
{"sessions":[{"id":"abc","label":"Fix auth","updated_at":"2026-10-25T12:34:56Z","status":"idle"}],"cursor":"..."}
```

- Render the rows in order. Use the ID as the key, never the label.
- Near the bottom, run `orchid list --cursor TOKEN` once. Append the rows and
  replace the saved cursor. Stop at `null`; a last page can be empty if only
  duplicates or archived IDs remained.
- Use `--limit N` on each request for a different page size. `orchid list --all`
  retrieves everything in activity order, reading metadata for each session.
- Treat the cursor as opaque. Later activity won't shift pages, but labels
  and archive state are live. On refresh or cursor expiry, restart without a
  cursor and replace the rows. Ignore stale responses from earlier requests.

## Fuzzy search

On first search, run `orchid labels` once. It returns `{sessions: [{id, label}]}`
for all unarchived sessions, not just loaded pages. Order is unspecified.
Cache this array per configuration root until refresh or a session change.

```text
on_query_changed(query):
    if query is empty: show saved browse rows and resume paging
    else: show best 100 fuzzy matches from the entire cached array
on_select(row): open session by row.id
```

Match each label, falling back to ID for null or empty labels. Keep the ID
attached to each candidate and display a short ID to distinguish equal labels.
Use `orchid get ID` only when opening a session. If it's been archived since
search began, refresh the cache. Never run a command per keystroke.

For example, with `jq` and `fzf` already available:

```sh
orchid labels | jq -r '.sessions[] | [.id, (.label // .id)] | @tsv' |
  fzf --delimiter='\t' --nth=2 | cut -f1
```

## Storage

The CLI manages `sessions/.index` (activity IDs), `.labels.jsonl` (label
changes and archive markers) and `.index.lock` (lock and generation).
The first use on an existing store scans metadata once and orders by
`updated_at`. Rebuilding missing indexes expires cursors. Subsequent `labels`
requests read only the label log, not individual session metadata files.
