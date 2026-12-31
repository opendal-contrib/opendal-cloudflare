# Apache OpenDAL™ Cloudflare Workers KV Service

[![CI](https://github.com/opendal-contrib/opendal-cloudflare/actions/workflows/ci.yml/badge.svg)](https://github.com/opendal-contrib/opendal-cloudflare/actions/workflows/ci.yml)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/LICENSE)

> **Note:** This project is maintained by the Apache OpenDAL™ PMC as a community-supported out-of-tree component under `opendal-contrib`. It is developed and released independently outside the Apache Software Foundation (ASF) release process. Apache OpenDAL, OpenDAL, and Apache are trademarks of the Apache Software Foundation.

`opendal-service-cloudflare-kv` provides access to Cloudflare Workers KV for
applications built with Apache OpenDAL™.


## Use with `opendal-core`

Add the split crates directly:

```shell
cargo add opendal-core opendal-service-cloudflare-kv
```

Pass a configured service builder to `Operator::new`:

```rust
use opendal_core::{Operator, OperatorRegistry, Result};
use opendal_service_cloudflare_kv::{register_cloudflare_kv_service, CloudflareKv};

fn build_operator(builder: CloudflareKv) -> Result<Operator> {
    Operator::new(builder)
}

fn register_for_uri() {
    register_cloudflare_kv_service(OperatorRegistry::get());
}
```

`register_for_uri` is only needed for scheme-driven construction through
`Operator::from_uri` or `Operator::via_iter`.

Services that send HTTP requests also require an HTTP transport in
`OperationContext`. See the
[`opendal-core` composition example](https://crates.io/crates/opendal-core).

## Testing

Run the offline tests from this directory with `cargo test`. They use an
in-process HTTP transport and need no Cloudflare credentials. The ignored live
test requires `OPENDAL_TEST=cloudflare-kv` and the `OPENDAL_CLOUDFLARE_KV_*`
settings for a disposable Workers KV namespace. See
[TESTING.md](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/TESTING.md)
for setup, cleanup, and commands.

## Documentation

- [Service configuration and examples](https://opendal.apache.org/services/cloudflare-kv)
- [Rust API documentation](https://docs.rs/opendal-service-cloudflare-kv)
- [Apache OpenDAL documentation](https://opendal.apache.org/docs/)

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/LICENSE) and [NOTICE](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/NOTICE).
