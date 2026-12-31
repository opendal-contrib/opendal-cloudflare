// Licensed to the Apache Software Foundation (ASF) under one
// or more contributor license agreements.  See the NOTICE file
// distributed with this work for additional information
// regarding copyright ownership.  The ASF licenses this file
// to you under the Apache License, Version 2.0 (the
// "License"); you may not use this file except in compliance
// with the License.  You may obtain a copy of the License at
//
//   http://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing,
// software distributed under the License is distributed on an
// "AS IS" BASIS, WITHOUT WARRANTIES OR CONDITIONS OF ANY
// KIND, either express or implied.  See the License for the
// specific language governing permissions and limitations
// under the License.

use std::panic::AssertUnwindSafe;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures::FutureExt;
use opendal_core::raw::build_absolute_path;
use opendal_core::{ErrorKind, HttpTransporter, OperationContext, Operator};
use opendal_http_transport_reqwest::ReqwestTransport;
use opendal_service_cloudflare_kv::CloudflareKv;

type LiveResult = std::result::Result<(), String>;

const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);
const KV_VISIBILITY_TIMEOUT: Duration = Duration::from_secs(90);
const KV_VISIBILITY_POLL: Duration = Duration::from_secs(2);

fn setting(name: &str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => value,
        Ok(_) => panic!("{name} is empty; set it to a disposable Cloudflare KV value"),
        Err(_) => panic!("{name} is required; export the variables documented in TESTING.md"),
    }
}

fn optional_setting(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn unique_prefix() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    format!("opendal-kv-live-{millis}-{}", std::process::id())
}

fn join_root(base: &str, prefix: &str) -> String {
    let base = base.trim_end_matches('/');
    if base.is_empty() {
        format!("/{prefix}/")
    } else {
        format!("{base}/{prefix}/")
    }
}

#[tokio::test]
#[ignore = "requires OPENDAL_TEST=cloudflare-kv and live Cloudflare KV credentials; see TESTING.md"]
async fn live_cloudflare_kv_roundtrip() {
    let selected = matches!(
        std::env::var("OPENDAL_TEST").as_deref(),
        Ok("cloudflare-kv" | "cloudflare_kv")
    );
    assert!(
        selected,
        "set OPENDAL_TEST=cloudflare-kv to opt in to the live Cloudflare KV test"
    );

    let base_root =
        optional_setting("OPENDAL_CLOUDFLARE_KV_ROOT").unwrap_or_else(|| "/".to_string());
    if base_root.split('/').any(|component| component == "..") {
        panic!(
            "OPENDAL_CLOUDFLARE_KV_ROOT must not contain a standalone '..' component: {base_root}"
        );
    }
    let root = join_root(&base_root, &unique_prefix());
    let api_token = setting("OPENDAL_CLOUDFLARE_KV_API_TOKEN");
    let account_id = setting("OPENDAL_CLOUDFLARE_KV_ACCOUNT_ID");
    let namespace_id = setting("OPENDAL_CLOUDFLARE_KV_NAMESPACE_ID");
    let mut config = vec![
        ("api_token".to_string(), api_token),
        ("account_id".to_string(), account_id),
        ("namespace_id".to_string(), namespace_id),
        ("root".to_string(), root),
    ];
    if let Some(ttl) = optional_setting("OPENDAL_CLOUDFLARE_KV_DEFAULT_TTL") {
        config.push(("default_ttl".to_string(), ttl));
    }

    let context = OperationContext::new()
        .with_http_transport(HttpTransporter::new(ReqwestTransport::default()));
    let op = Operator::from_iter::<CloudflareKv>(config)
        .expect("build Cloudflare KV operator")
        .with_context(context);

    let path = "probe.txt";
    let stored_key = build_absolute_path(&op.info().root(), path);
    println!("live Cloudflare KV stored key: {stored_key}");

    let checks = match tokio::time::timeout(
        CHECK_TIMEOUT,
        AssertUnwindSafe(check_kv(&op, path)).catch_unwind(),
    )
    .await
    {
        Ok(Ok(result)) => result,
        Ok(Err(payload)) => Err(format!(
            "check panicked: {}",
            payload
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("non-string panic payload")
        )),
        Err(_) => Err(format!(
            "check timed out after {}s",
            CHECK_TIMEOUT.as_secs()
        )),
    };

    let cleanup = match tokio::time::timeout(CLEANUP_TIMEOUT, op.delete(path)).await {
        Ok(Ok(())) => Ok(()),
        Ok(Err(err)) => Err(format!("delete: {err}")),
        Err(_) => Err(format!(
            "delete timed out after {}s",
            CLEANUP_TIMEOUT.as_secs()
        )),
    };
    if let Err(err) = &cleanup {
        eprintln!("live Cloudflare KV cleanup failed for stored key {stored_key}: {err}");
    }

    match (checks, cleanup) {
        (Ok(()), Ok(())) => {}
        (Err(check), Ok(())) => {
            panic!("live Cloudflare KV check failed for stored key {stored_key}: {check}")
        }
        (Ok(()), Err(cleanup)) => {
            panic!("live Cloudflare KV cleanup failed for stored key {stored_key}: {cleanup}")
        }
        (Err(check), Err(cleanup)) => panic!(
            "live Cloudflare KV check failed for stored key {stored_key}: {check}; cleanup failed for stored key {stored_key}: {cleanup}"
        ),
    }
}

async fn check_kv(op: &Operator, path: &str) -> LiveResult {
    let contents = b"cloudflare kv live probe";
    op.write(path, contents.as_slice())
        .await
        .map_err(|err| format!("write {path}: {err}"))?;

    let visibility = tokio::time::timeout(KV_VISIBILITY_TIMEOUT, async {
        loop {
            match op.read(path).await {
                Ok(read) if read.to_bytes().as_ref() == contents => return Ok(()),
                Ok(_) => {}
                Err(err)
                    if matches!(
                        err.kind(),
                        ErrorKind::PermissionDenied
                            | ErrorKind::ConfigInvalid
                            | ErrorKind::Unsupported
                    ) =>
                {
                    return Err(format!("read {path}: {err}"));
                }
                Err(_) => {}
            }
            tokio::time::sleep(KV_VISIBILITY_POLL).await;
        }
    })
    .await;
    match visibility {
        Ok(result) => result,
        Err(_) => Err(format!(
            "{path} was not visible within {}s",
            KV_VISIBILITY_TIMEOUT.as_secs()
        )),
    }
}
