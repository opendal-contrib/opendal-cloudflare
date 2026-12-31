# Testing

The repository has two test layers:

- The default suite is offline. It runs unit tests, doctests, and behavior
  tests that attach an in-process HTTP transport to the real service builders
  and `Operator` values. No Cloudflare account, network access, or credentials
  are required.
- The live tests are ignored by default and opt-in. They call the real
  Cloudflare API only for disposable resources and never run in CI.

Run the full offline suite from a clean checkout:

```shell
cargo test --workspace
```

Run only the offline behavior tests:

```shell
cargo test --manifest-path d1/Cargo.toml --test offline
cargo test --manifest-path cloudflare-kv/Cargo.toml --test offline
```

The offline tests check request signing, paths, D1 SQL, KV multipart writes,
root mapping, configuration parsing from the documented settings, and
end-to-end operator operations without making live requests.

## Environment

Both live tests use the variables in [`.env.example`](./.env.example):

| Service | Variable | Purpose |
| :--- | :--- | :--- |
| D1 | `OPENDAL_D1_TOKEN` | Cloudflare API token with D1 Edit permission |
| D1 | `OPENDAL_D1_ACCOUNT_ID` | Cloudflare account ID |
| D1 | `OPENDAL_D1_DATABASE_ID` | Disposable D1 database ID |
| D1 | `OPENDAL_D1_TABLE` | Table name created from the schema |
| D1 | `OPENDAL_D1_KEY_FIELD` | Primary key or unique key column |
| D1 | `OPENDAL_D1_VALUE_FIELD` | Binary (`BLOB`) value column |
| D1 | `OPENDAL_D1_ROOT` (optional) | Disposable root prefix for D1 keys |
| Cloudflare KV | `OPENDAL_CLOUDFLARE_KV_ROOT` | Disposable root prefix inside the namespace |
| Cloudflare KV | `OPENDAL_CLOUDFLARE_KV_API_TOKEN` | Cloudflare API token with Workers KV Storage Edit permission |
| Cloudflare KV | `OPENDAL_CLOUDFLARE_KV_ACCOUNT_ID` | Cloudflare account ID |
| Cloudflare KV | `OPENDAL_CLOUDFLARE_KV_NAMESPACE_ID` | Disposable Workers KV namespace ID |
| Cloudflare KV | `OPENDAL_CLOUDFLARE_KV_DEFAULT_TTL` (optional) | Default write TTL of at least 60 seconds |

The tests read the process environment only and do not load `.env` files
automatically. The active `.env.example` assignments are empty so copying it
does not create shell redirects; fill in only the service you plan to test and
quote values containing shell metacharacters. Copy `.env.example` to a local
untracked `.env` if convenient, then export it for the command you want to run
in a POSIX shell:

```shell
set -a
. ./.env
set +a
```

`.env` is ignored by Git. Never commit tokens, account IDs, database IDs, or
namespace IDs. The live tests are ignored by default and also require both
`--ignored` and `OPENDAL_TEST` plus credentials, so a default `cargo test` run
never contacts Cloudflare.

Each live test appends a unique `opendal-*-live-<timestamp>-<pid>/` prefix to
the configured root and writes one `probe.txt` path. Operator roots have a
leading slash, while D1 and Cloudflare KV store keys without it. Before
writing, the test prints the exact stored key from
`raw::build_absolute_path(op.info().root(), "probe.txt")`; cleanup failures
include the same key. Each test bounds the whole check and the independent
cleanup delete with timeouts, protects cleanup when the check fails, times out,
or panics, and reports both failures. Only that single probe key is deleted,
and no table, database, or namespace is deleted, so use dedicated disposable
resources and remove them yourself when finished.

The D1 live smoke test writes one probe key, reads it, and checks its stat
metadata. The Cloudflare KV live smoke test writes one probe key once and
retries reads until the value is visible within a 90-second bounded deadline; it
does not overwrite the key. Overwrites, conditional reads, listings, and
directory markers are covered by the offline tests.

## Cloudflare D1

1. Create a disposable D1 database in the Cloudflare dashboard and create an
   API token with D1 Edit permission. Record the account ID, database ID, and
   token in the `OPENDAL_D1_*` variables.
2. Apply the schema in [`fixtures/d1/schema.sql`](./fixtures/d1/schema.sql)
   in the D1 console or through the D1 query API:

   ```sql
   CREATE TABLE IF NOT EXISTS opendal_kv (
       "key" TEXT PRIMARY KEY NOT NULL,
       "value" BLOB
   );
   ```

   Set `OPENDAL_D1_TABLE=opendal_kv`, `OPENDAL_D1_KEY_FIELD=key`, and
   `OPENDAL_D1_VALUE_FIELD=value`. You can choose other names, but the key
   field must have a primary key or unique constraint because writes use
   `INSERT ... ON CONFLICT(key) DO UPDATE`, and the value field must store
   binary data (`BLOB`). D1 writes are limited to 1 MB per value.
3. Optionally set `OPENDAL_D1_ROOT` to a dedicated disposable prefix. The live
   test adds its own unique prefix under this root.

Run the live D1 test:

```shell
export OPENDAL_TEST=d1
cargo test --manifest-path d1/Cargo.toml --test live -- --ignored --nocapture
```

## Cloudflare Workers KV

1. Create a dedicated disposable Workers KV namespace in the Cloudflare
   dashboard. Create an API token with Workers KV Storage Edit permission and
   record the account ID, namespace ID, and token in the
   `OPENDAL_CLOUDFLARE_KV_*` variables.
2. Set `OPENDAL_CLOUDFLARE_KV_ROOT` to a dedicated disposable prefix (for
   example `/opendal-tests/`). The live test appends its own unique prefix
   below this root. Optionally set `OPENDAL_CLOUDFLARE_KV_DEFAULT_TTL` to a
   duration of at least 60 seconds.

   Test-only guard: the live test rejects `OPENDAL_CLOUDFLARE_KV_ROOT` values
   containing a standalone `..` path component before requiring credentials or
   making requests, because 0.60 root normalization preserves `..` while the
   HTTP client URL parser folds it. Dotted names, repeated slashes, and `.`
   components remain valid.

Run the live Cloudflare KV test:

```shell
export OPENDAL_TEST=cloudflare-kv
cargo test --manifest-path cloudflare-kv/Cargo.toml --test live -- --ignored --nocapture
```

Cloudflare KV is eventually consistent and limits writes to the same key to
one per second; the live test avoids rapid overwrites and retries reads within
the visibility deadline instead.

If a live run is interrupted before cleanup finishes, remove only the printed
stored key from your disposable resource. Do not delete other keys or resources
outside that key.
