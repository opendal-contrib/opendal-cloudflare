# opendal-cloudflare

[![CI](https://github.com/opendal-contrib/opendal-cloudflare/actions/workflows/ci.yml/badge.svg)](https://github.com/opendal-contrib/opendal-cloudflare/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/LICENSE)

> **Note:** This project is maintained by the Apache OpenDAL™ PMC as a community-supported out-of-tree component under `opendal-contrib`. It is developed and released independently outside the Apache Software Foundation (ASF) release process. Apache OpenDAL, OpenDAL, and Apache are trademarks of the Apache Software Foundation.

Cloudflare KV and D1 services for Apache OpenDAL™ (community-supported).

## Crates

| Crate | Path |
| :--- | :--- |
| `opendal-service-cloudflare-kv` | [`cloudflare-kv`](./cloudflare-kv) |
| `opendal-service-d1` | [`d1`](./d1) |

## Development

The default test suite runs offline with an in-process HTTP transport and needs
no Cloudflare credentials:

```shell
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps
```

See [TESTING.md](./TESTING.md) for the `.env.example` settings, the D1 schema
in [`fixtures/d1/schema.sql`](./fixtures/d1/schema.sql), Cloudflare KV
setup, and the opt-in live test commands for disposable resources.

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/LICENSE) and [NOTICE](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/NOTICE).
