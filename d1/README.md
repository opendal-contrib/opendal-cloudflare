# opendal-service-d1

[![CI](https://github.com/opendal-contrib/opendal-cloudflare/actions/workflows/ci.yml/badge.svg)](https://github.com/opendal-contrib/opendal-cloudflare/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/opendal-service-d1.svg)](https://crates.io/crates/opendal-service-d1)
[![docs.rs](https://img.shields.io/docsrs/opendal-service-d1)](https://docs.rs/opendal-service-d1)
[![License](https://img.shields.io/badge/License-Apache_2.0-blue.svg)](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/LICENSE)

> **Note:** `opendal-service-d1` is independently developed and released by the opendal-contrib community and maintained outside the Apache Software Foundation (ASF). It is derived from the Cloudflare D1 service implementation originally developed in Apache OpenDAL. The Apache OpenDAL PMC does not maintain, audit, endorse, provide user support, or handle security/CVE reports for this project. Apache OpenDAL, OpenDAL, and Apache are trademarks of the Apache Software Foundation.

`opendal-service-d1` provides a storage backend backed by Cloudflare D1 for applications built with Apache OpenDAL™.

## Compatibility

| Crate version | `opendal-core` |
| :--- | :--- |
| 0.60.0 | 0.60.0 |

## Use with `opendal-core`

Add `opendal-core`, an HTTP transport, and this crate:

```shell
cargo add opendal-core opendal-http-transport-reqwest opendal-service-d1
```

Pass a configured service builder to `Operator::new`, then attach the HTTP
transport to the operator's `OperationContext`:

```rust
use opendal_core::{HttpTransporter, OperationContext, Operator, Result};
use opendal_http_transport_reqwest::ReqwestTransport;
use opendal_service_d1::D1;

fn build_operator(builder: D1) -> Result<Operator> {
    let context = OperationContext::new()
        .with_http_transport(HttpTransporter::new(ReqwestTransport::default()));
    Ok(Operator::new(builder)?.with_context(context))
}
```

Scheme-driven construction through `Operator::from_uri` or `Operator::via_iter`
uses the process-wide registry. Register this service's scheme with the
released `OperatorRegistry` API:

```rust
use opendal_core::OperatorRegistry;
use opendal_service_d1::register_d1_service;

fn register_for_uri() {
    register_d1_service(OperatorRegistry::get());
}
```

The `d1` scheme accepts `d1://<account_id>/<database_id>/<root>`; the root path
is optional. Register a process-wide HTTP transport with
`HttpTransporter::install_default` or register the reqwest HTTP context factory
with `register_http_context(OperatorRegistry::get())` before loading operators
that send HTTP requests. Direct construction through `Operator::new` or
`Operator::from_iter` does not require service registration.

## Testing

Run the offline tests from this directory with `cargo test`. They use an
in-process HTTP transport and need no Cloudflare credentials. The ignored live
test requires `OPENDAL_TEST=d1` and the `OPENDAL_D1_*` settings for a
disposable D1 database and table. See
[TESTING.md](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/TESTING.md)
for the schema, setup, cleanup, and commands.

## Documentation

- [Service configuration reference](https://opendal.apache.org/services/d1)
- [crates.io package](https://crates.io/crates/opendal-service-d1)
- [docs.rs API documentation](https://docs.rs/opendal-service-d1)
- [Apache OpenDAL documentation](https://opendal.apache.org/docs/)

## License

Licensed under the Apache License, Version 2.0. See [LICENSE](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/LICENSE) and [NOTICE](https://github.com/opendal-contrib/opendal-cloudflare/blob/main/NOTICE).
