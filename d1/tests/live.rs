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
use opendal_service_d1::D1;

type LiveResult = std::result::Result<(), String>;

fn setting(name: &str) -> String {
    match std::env::var(name) {
        Ok(value) if !value.is_empty() && value != "__OPENDAL_TEST_UNSET__" => value,
        Ok(_) => panic!("{name} is empty; set it to a disposable Cloudflare D1 value"),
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
    let run = unique_prefix();
    let root = join_root(&base_root, &run);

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

    let paths = ["probe.txt", "empty.txt"];
    let checks = check_d1(&op, paths).await;
    let cleanup = cleanup_d1(&op, &paths).await;
    if let Err(err) = &cleanup {
        eprintln!("live D1 cleanup failed under {root}: {err}");
    }
    check_outcome(&root, checks, cleanup);
}

async fn check_d1(op: &Operator, paths: [&str; 2]) -> LiveResult {
    let contents = b"d1 live probe";
    op.write(paths[0], contents.as_slice())
        .await
        .map_err(|err| format!("write {}: {err}", paths[0]))?;
    let read = op
        .read(paths[0])
        .await
        .map_err(|err| format!("read {}: {err}", paths[0]))?;
    if read.to_bytes().as_ref() != contents {
        return Err("D1 read returned different bytes".to_string());
    }
    let stat = op
        .stat(paths[0])
        .await
        .map_err(|err| format!("stat {}: {err}", paths[0]))?;
    if !stat.is_file() || stat.content_length() != contents.len() as u64 {
        return Err(format!("unexpected D1 stat metadata: {stat:?}"));
    }

    let updated = b"d1 live probe updated";
    op.write(paths[0], updated.as_slice())
        .await
        .map_err(|err| format!("overwrite {}: {err}", paths[0]))?;
    if op
        .read(paths[0])
        .await
        .map_err(|err| format!("read {} after overwrite: {err}", paths[0]))?
        .to_bytes()
        .as_ref()
        != updated
    {
        return Err("D1 overwrite did not replace the stored bytes".to_string());
    }

    op.write(paths[1], "")
        .await
        .map_err(|err| format!("write {}: {err}", paths[1]))?;
    let empty = op
        .read(paths[1])
        .await
        .map_err(|err| format!("read {}: {err}", paths[1]))?;
    if !empty.is_empty() {
        return Err("D1 empty value did not read back empty".to_string());
    }
    if op
        .stat(paths[1])
        .await
        .map_err(|err| format!("stat {}: {err}", paths[1]))?
        .content_length()
        != 0
    {
        return Err("D1 empty value must report a zero content length".to_string());
    }

    op.delete(paths[1])
        .await
        .map_err(|err| format!("delete {}: {err}", paths[1]))?;
    match op.stat(paths[1]).await {
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        Err(err) => return Err(format!("stat {} after delete: {err}", paths[1])),
        Ok(_) => return Err("D1 deleted value is still present".to_string()),
    }
    Ok(())
}

async fn cleanup_d1(op: &Operator, paths: &[&str]) -> LiveResult {
    let mut errors = Vec::new();
    for path in paths {
        if let Err(err) = op.delete(path).await {
            errors.push(format!("delete {path}: {err}"));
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
        (Err(check), Ok(())) => panic!("live D1 checks failed under {root}: {check}"),
        (Ok(()), Err(cleanup)) => panic!("live D1 cleanup failed under {root}: {cleanup}"),
        (Err(check), Err(cleanup)) => {
            panic!("live D1 checks failed under {root}: {check}; cleanup failed: {cleanup}")
        }
    }
}
