# Tailr backlog (syslog / multi-host UX)

Parked after shipping UX 1–9 (path-aware filter, `.gz` list+read, mtime, current-first listing, host jump, empty states, sort, remember path, bind docs).

## 10. Bookmark a host

- Persist host folders (not only files) in the sidebar, similar to Recent.
- Jump/expand one click without typing the IP again.
- Scope: browser localStorage first; optional server-side later.

## 11. Multi-file search within one IP

- Search a string across that host’s **current** (non-rotated) logs.
- Cap scanned files/bytes; stream or paginate hits.
- UI: action on a host folder → results list → open file at hit.

## 12. Hide empty / barren IP folders

- Optional toggle: hide host dirs with no listable current logs (or only history/`.gz`).
- Must stay cheap after large-tree listing fixes (`LimitNOFILE`, no dir_has_text_files prune, prefer-current cap).
- Prefer server hint (counts) over probing every folder from the client.
