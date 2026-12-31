# opendal-cloudflare

[![CI](https://github.com/opendal-contrib/opendal-cloudflare/actions/workflows/ci.yml/badge.svg)](https://github.com/opendal-contrib/opendal-cloudflare/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/LICENSE)

> **Note:** This repository is independently developed and released by the opendal-contrib community and maintained outside the Apache Software Foundation (ASF). It is derived from the Cloudflare Workers KV and D1 service implementations originally developed in Apache OpenDAL. The Apache OpenDAL PMC does not maintain, audit, endorse, provide user support, or handle security/CVE reports for this project. Apache OpenDAL, OpenDAL, and Apache are trademarks of the Apache Software Foundation.

Cloudflare Workers KV and D1 services for applications built with Apache OpenDAL™, maintained independently by the opendal-contrib community.

## Crates

| Crate | Path | Registry | API docs |
| :--- | :--- | :--- | :--- |
| `opendal-service-cloudflare-kv` | [`cloudflare-kv`](./cloudflare-kv) | [crates.io](https://crates.io/crates/opendal-service-cloudflare-kv) | [docs.rs](https://docs.rs/opendal-service-cloudflare-kv) |
| `opendal-service-d1` | [`d1`](./d1) | [crates.io](https://crates.io/crates/opendal-service-d1) | [docs.rs](https://docs.rs/opendal-service-d1) |

## Compatibility

| Crate | Version | `opendal-core` |
| :--- | :--- | :--- |
| `opendal-service-cloudflare-kv` | 0.60.0 | 0.60.0 |
| `opendal-service-d1` | 0.60.0 | 0.60.0 |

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
