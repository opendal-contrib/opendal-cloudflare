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

use std::time::{SystemTime, UNIX_EPOCH};

use opendal_core::{ErrorKind, HttpTransporter, OperationContext, Operator};
use opendal_http_transport_reqwest::ReqwestTransport;
use opendal_service_cloudflare_kv::CloudflareKv;

type LiveResult = std::result::Result<(), String>;

fn setting(name: &str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() && value != "__OPENDAL_TEST_UNSET__" => value,
        Ok(_) => panic!("{name} is empty; set it to a disposable Cloudflare KV value"),
        Err(_) => panic!("{name} is required; export the variables documented in TESTING.md"),
    }
}

fn optional_setting(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty() && value != "__OPENDAL_TEST_UNSET__")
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
    let run = unique_prefix();
    let root = join_root(&base_root, &run);
    let mut config = vec![
        (
            "api_token".to_string(),
            setting("OPENDAL_CLOUDFLARE_KV_API_TOKEN"),
        ),
        (
            "account_id".to_string(),
            setting("OPENDAL_CLOUDFLARE_KV_ACCOUNT_ID"),
        ),
        (
            "namespace_id".to_string(),
            setting("OPENDAL_CLOUDFLARE_KV_NAMESPACE_ID"),
        ),
        ("root".to_string(), root.clone()),
    ];
    if let Some(ttl) = optional_setting("OPENDAL_CLOUDFLARE_KV_DEFAULT_TTL") {
        config.push(("default_ttl".to_string(), ttl));
    }

    let context = OperationContext::new()
        .with_http_transport(HttpTransporter::new(ReqwestTransport::default()));
    let op = Operator::from_iter::<CloudflareKv>(config)
        .expect("build Cloudflare KV operator")
        .with_context(context);

    let probe = "probe.txt";
    let deleted = "deleted.txt";
    let checks = check_kv(&op, probe, deleted).await;
    let cleanup = cleanup_kv(&op, &[probe, deleted]).await;
    if let Err(err) = &cleanup {
        eprintln!("live Cloudflare KV cleanup failed under {root}: {err}");
    }
    check_outcome(&root, checks, cleanup);
}

async fn check_kv(op: &Operator, probe: &str, deleted: &str) -> LiveResult {
    let contents = b"cloudflare kv live probe";
    op.write(probe, contents.as_slice())
        .await
        .map_err(|err| format!("write {probe}: {err}"))?;
    let read = op
        .read(probe)
        .await
        .map_err(|err| format!("read {probe}: {err}"))?;
    if read.to_bytes().as_ref() != contents {
        return Err("Cloudflare KV read returned different bytes".to_string());
    }
    let stat = op
        .stat(probe)
        .await
        .map_err(|err| format!("stat {probe}: {err}"))?;
    if !stat.is_file() || stat.content_length() != contents.len() as u64 {
        return Err(format!("unexpected Cloudflare KV stat metadata: {stat:?}"));
    }
    let etag = stat
        .etag()
        .ok_or_else(|| "Cloudflare KV stat is missing an etag".to_string())?
        .to_string();
    let conditional = op
        .read_with(probe)
        .if_match(&etag)
        .await
        .map_err(|err| format!("conditional read {probe}: {err}"))?;
    if conditional.to_bytes().as_ref() != contents {
        return Err("Cloudflare KV conditional read returned different bytes".to_string());
    }

    let updated = b"cloudflare kv live probe updated";
    op.write(probe, updated.as_slice())
        .await
        .map_err(|err| format!("overwrite {probe}: {err}"))?;
    if op
        .read(probe)
        .await
        .map_err(|err| format!("read {probe} after overwrite: {err}"))?
        .to_bytes()
        .as_ref()
        != updated
    {
        return Err("Cloudflare KV overwrite did not replace the stored bytes".to_string());
    }

    op.write(deleted, "delete me")
        .await
        .map_err(|err| format!("write {deleted}: {err}"))?;
    op.delete(deleted)
        .await
        .map_err(|err| format!("delete {deleted}: {err}"))?;
    match op.stat(deleted).await {
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(format!("stat {deleted} after delete: {err}")),
        Ok(_) => return Err("Cloudflare KV deleted value is still present".to_string()),
    }
    Ok(())
}

async fn cleanup_kv(op: &Operator, paths: &[&str]) -> LiveResult {
    let mut errors = Vec::new();
    for path in paths {
        match op.stat(path).await {
            Ok(_) => {
                if let Err(err) = op.delete(path).await {
                    errors.push(format!("delete {path}: {err}"));
                }
            }
            Err(err) if err.kind() == ErrorKind::NotFound => {}
            Err(err) => errors.push(format!("stat {path}: {err}")),
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

fn check_outcome(root: &str, checks: LiveResult, cleanup: LiveResult) {
    match (checks, cleanup) {
        (Ok(()), Ok(())) => {}
        (Err(check), Ok(())) => panic!("live Cloudflare KV checks failed under {root}: {check}"),
        (Ok(()), Err(cleanup)) => {
            panic!("live Cloudflare KV cleanup failed under {root}: {cleanup}")
        }
        (Err(check), Err(cleanup)) => panic!(
            "live Cloudflare KV checks failed under {root}: {check}; cleanup failed: {cleanup}"
        ),
    }
}
