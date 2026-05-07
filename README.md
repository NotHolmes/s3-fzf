# s3-fzf

`s3-fzf` is a native terminal fuzzy finder and directory browser for S3 objects.

```bash
s3-fzf --bucket my-bucket --prefix logs/ --region us-east-1
```

It uses the standard AWS SDK credential chain, so environment variables, shared
AWS config, and `AWS_PROFILE` work without additional flags. Selecting an object
prints its URI to stdout:

```text
s3://my-bucket/logs/example.txt
```

The UI has two modes:

- With an empty query, it behaves like a file explorer. It lists one S3 prefix at
  a time using S3's `/` delimiter support, so child folders are loaded only when
  opened.
- Bucket-wide search indexing starts in the background when the UI opens. With a
  non-empty query, the UI searches the pages indexed so far and marks results as
  partial while loading continues.

Controls:

- Type to fuzzy-filter entries in the current directory.
- Query typing is debounced from fuzzy ranking, so edits stay responsive even
  when the bucket is large.
- If you type before the first bucket-wide page arrives, a loading screen is
  shown and the query remains editable.
- `Enter` opens a directory or selects a file.
- `Right` opens the selected directory.
- `Backspace` edits the query; when the query is empty, it goes to the parent directory.
- `Left` goes to the parent directory.
- `Esc` or `Ctrl-c` cancels without printing anything.

Use `--max-keys <n>` only when you intentionally want to cap large per-directory
listings.
