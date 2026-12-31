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

use std::any::Any;
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use futures::FutureExt;
use http::{Request, Response};
use opendal_core::{
    Buffer, Error, ErrorKind, HttpBody, HttpTransport, HttpTransporter, OperationContext, Operator,
    Result,
};
use opendal_http_transport_reqwest::ReqwestTransport;
use opendal_service_cloudflare_kv::CloudflareKv;

type LiveResult = std::result::Result<(), String>;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const CHECK_TIMEOUT: Duration = Duration::from_secs(120);
const CLEANUP_TIMEOUT: Duration = Duration::from_secs(30);
const KV_VISIBILITY_TIMEOUT: Duration = Duration::from_secs(90);
const KV_VISIBILITY_POLL: Duration = Duration::from_secs(2);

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

struct TimeoutTransport {
    inner: HttpTransporter,
    timeout: Duration,
}

impl HttpTransport for TimeoutTransport {
    async fn fetch(&self, req: Request<Buffer>) -> Result<Response<HttpBody>> {
        match tokio::time::timeout(self.timeout, self.inner.fetch(req)).await {
            Ok(result) => result,
            Err(_) => Err(Error::new(
                ErrorKind::Unexpected,
                format!("HTTP request timed out after {}s", self.timeout.as_secs()),
            )
            .set_temporary()),
        }
    }
}

fn bounded_transport() -> HttpTransporter {
    HttpTransporter::new(TimeoutTransport {
        inner: HttpTransporter::new(ReqwestTransport::default()),
        timeout: REQUEST_TIMEOUT,
    })
}

async fn bounded<T>(
    label: &str,
    timeout: Duration,
    future: impl Future<Output = Result<T>>,
) -> std::result::Result<T, String> {
    match tokio::time::timeout(timeout, future).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(err)) => Err(format!("{label}: {err}")),
        Err(_) => Err(format!("{label} timed out after {}s", timeout.as_secs())),
    }
}

async fn cleanup_keys(
    paths: &[&str],
    mut delete: impl AsyncFnMut(&str) -> std::result::Result<(), String>,
) -> LiveResult {
    let mut errors = Vec::new();
    for path in paths {
        if let Err(err) = delete(path).await {
            errors.push(err);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors.join("; "))
    }
}

async fn run_check(check: impl Future<Output = LiveResult>) -> LiveResult {
    let guarded = AssertUnwindSafe(async {
        match tokio::time::timeout(CHECK_TIMEOUT, check).await {
            Ok(result) => result,
            Err(_) => Err(format!(
                "checks timed out after {}s",
                CHECK_TIMEOUT.as_secs()
            )),
        }
    });
    match guarded.catch_unwind().await {
        Ok(result) => result,
        Err(payload) => Err(format!("checks panicked: {}", panic_message(payload))),
    }
}

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_string()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_string()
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
    println!("live Cloudflare KV owned prefix: {root}");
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

    let context = OperationContext::new().with_http_transport(bounded_transport());
    let op = Operator::from_iter::<CloudflareKv>(config)
        .expect("build Cloudflare KV operator")
        .with_context(context);

    let owned = ["probe.txt"];
    let checks = run_check(check_kv(&op, owned[0])).await;
    let cleanup = cleanup_kv(&op, &owned).await;
    if let Err(err) = &cleanup {
        eprintln!("live Cloudflare KV cleanup failed under {root}: {err}");
    }
    check_outcome(&root, checks, cleanup);
}

async fn check_kv(op: &Operator, path: &str) -> LiveResult {
    let contents = b"cloudflare kv live probe";
    bounded(
        &format!("write {path}"),
        REQUEST_TIMEOUT,
        op.write(path, contents.as_slice()),
    )
    .await?;

    let deadline = Instant::now() + KV_VISIBILITY_TIMEOUT;
    let mut last: String;
    loop {
        match tokio::time::timeout(REQUEST_TIMEOUT, op.read(path)).await {
            Ok(Ok(read)) => {
                let bytes = read.to_bytes();
                if bytes.as_ref() == contents {
                    return Ok(());
                }
                last = format!("read {path} returned {} bytes", bytes.len());
            }
            Ok(Err(err)) => {
                if matches!(
                    err.kind(),
                    ErrorKind::PermissionDenied | ErrorKind::ConfigInvalid | ErrorKind::Unsupported
                ) {
                    return Err(format!("read {path}: {err}"));
                }
                last = format!("read {path}: {err}");
            }
            Err(_) => {
                last = format!("read {path} timed out after {}s", REQUEST_TIMEOUT.as_secs());
            }
        }
        let now = Instant::now();
        if now >= deadline {
            return Err(format!(
                "{path} was not visible within {}s: {last}",
                KV_VISIBILITY_TIMEOUT.as_secs()
            ));
        }
        let remaining = deadline.saturating_duration_since(now);
        tokio::time::sleep(KV_VISIBILITY_POLL.min(remaining)).await;
    }
}

async fn cleanup_kv(op: &Operator, paths: &[&str]) -> LiveResult {
    cleanup_keys(paths, async |path| {
        bounded(&format!("delete {path}"), CLEANUP_TIMEOUT, op.delete(path)).await
    })
    .await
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

struct PendingTransport;

impl HttpTransport for PendingTransport {
    async fn fetch(&self, _req: Request<Buffer>) -> Result<Response<HttpBody>> {
        std::future::pending().await
    }
}

#[tokio::test]
async fn offline_timeout_helpers_bound_requests_and_operations() {
    let transport = TimeoutTransport {
        inner: HttpTransporter::new(PendingTransport),
        timeout: Duration::from_millis(20),
    };
    let request = Request::get("https://example.invalid/")
        .body(Buffer::new())
        .expect("build request");
    let err = transport
        .fetch(request)
        .await
        .err()
        .expect("transport must time out");
    assert_eq!(err.kind(), ErrorKind::Unexpected);
    assert!(err.is_temporary());
    assert!(err.to_string().contains("timed out"), "{err}");

    let err = bounded::<()>(
        "pending operation",
        Duration::from_millis(20),
        std::future::pending::<Result<()>>(),
    )
    .await
    .expect_err("operation must time out");
    assert!(err.contains("pending operation timed out"), "{err}");
}

#[tokio::test]
async fn offline_cleanup_attempts_all_owned_keys_and_reports_failures() {
    let paths = ["a", "b", "c"];
    let attempted = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let attempted_for_delete = attempted.clone();
    let err = cleanup_keys(&paths, async |path| {
        attempted_for_delete
            .lock()
            .expect("attempted lock")
            .push(path.to_string());
        if path == "a" || path == "c" {
            Err(format!("delete {path}: simulated failure"))
        } else {
            Ok(())
        }
    })
    .await
    .expect_err("cleanup must report failures");
    assert_eq!(
        attempted.lock().expect("attempted lock").as_slice(),
        ["a", "b", "c"]
    );
    assert!(err.contains("delete a: simulated failure"), "{err}");
    assert!(err.contains("delete c: simulated failure"), "{err}");
}

#[tokio::test]
async fn offline_run_check_catches_panics_for_cleanup() {
    let err = run_check(async {
        panic!("simulated check failure");
        #[allow(unreachable_code)]
        Ok(())
    })
    .await
    .expect_err("panic must become a check failure");
    assert!(
        err.contains("checks panicked: simulated check failure"),
        "{err}"
    );
}
