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
use opendal_core::{HttpTransporter, OperationContext, Operator};
use opendal_http_transport_reqwest::ReqwestTransport;
use opendal_service_d1::D1;

type LiveResult = std::result::Result<(), String>;

const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);

fn setting(name: &str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() => value,
        Ok(_) => panic!("{name} is empty; set it to a disposable Cloudflare D1 value"),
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
    format!("opendal-d1-live-{millis}-{}", std::process::id())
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
#[ignore = "requires OPENDAL_TEST=d1 and live Cloudflare D1 credentials; see TESTING.md"]
async fn live_d1_roundtrip() {
    assert_eq!(
        std::env::var("OPENDAL_TEST").as_deref(),
        Ok("d1"),
        "set OPENDAL_TEST=d1 to opt in to the live D1 test"
    );

    let token = setting("OPENDAL_D1_TOKEN");
    let account_id = setting("OPENDAL_D1_ACCOUNT_ID");
    let database_id = setting("OPENDAL_D1_DATABASE_ID");
    let table = setting("OPENDAL_D1_TABLE");
    let key_field = setting("OPENDAL_D1_KEY_FIELD");
    let value_field = setting("OPENDAL_D1_VALUE_FIELD");
    let base_root = optional_setting("OPENDAL_D1_ROOT").unwrap_or_else(|| "/".to_string());
    let root = join_root(&base_root, &unique_prefix());

    let context = OperationContext::new()
        .with_http_transport(HttpTransporter::new(ReqwestTransport::default()));
    let op = Operator::new(
        D1::default()
            .token(&token)
            .account_id(&account_id)
            .database_id(&database_id)
            .table(&table)
            .key_field(&key_field)
            .value_field(&value_field)
            .root(&root),
    )
    .expect("build D1 operator")
    .with_context(context);

    let path = "probe.txt";
    let stored_key = build_absolute_path(&op.info().root(), path);
    println!("live D1 stored key: {stored_key}");

    let checks = match tokio::time::timeout(
        CHECK_TIMEOUT,
        AssertUnwindSafe(check_d1(&op, path)).catch_unwind(),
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
        eprintln!("live D1 cleanup failed for stored key {stored_key}: {err}");
    }

    match (checks, cleanup) {
        (Ok(()), Ok(())) => {}
        (Err(check), Ok(())) => {
            panic!("live D1 check failed for stored key {stored_key}: {check}")
        }
        (Ok(()), Err(cleanup)) => {
            panic!("live D1 cleanup failed for stored key {stored_key}: {cleanup}")
        }
        (Err(check), Err(cleanup)) => panic!(
            "live D1 check failed for stored key {stored_key}: {check}; cleanup failed for stored key {stored_key}: {cleanup}"
        ),
    }
}

async fn check_d1(op: &Operator, path: &str) -> LiveResult {
    let contents = b"d1 live probe";
    op.write(path, contents.as_slice())
        .await
        .map_err(|err| format!("write {path}: {err}"))?;
    let read = op
        .read(path)
        .await
        .map_err(|err| format!("read {path}: {err}"))?;
    if read.to_bytes().as_ref() != contents {
        return Err("D1 read returned different bytes".to_string());
    }
    let stat = op
        .stat(path)
        .await
        .map_err(|err| format!("stat {path}: {err}"))?;
    if !stat.is_file() || stat.content_length() != contents.len() as u64 {
        return Err(format!("unexpected D1 stat metadata: {stat:?}"));
    }
    Ok(())
}
