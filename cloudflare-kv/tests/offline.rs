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

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::stream;
use http::{Method, Request, Response, StatusCode, header};
use opendal_core::raw::percent_decode_path;
use opendal_core::{
    Buffer, Error, ErrorKind, HttpBody, HttpTransport, HttpTransporter, OperationContext, Operator,
    Result,
};
use opendal_service_cloudflare_kv::CloudflareKv;
use serde_json::{Value, json};

#[derive(Clone, Debug)]
struct RequestRecord {
    method: Method,
    uri: String,
    authorization: Option<String>,
}

struct StoredEntry {
    value: Vec<u8>,
    metadata: Value,
}

#[derive(Default)]
struct MockState {
    entries: BTreeMap<String, StoredEntry>,
    requests: Vec<RequestRecord>,
    write_ttls: Vec<Option<String>>,
}

struct KvMock {
    state: Arc<Mutex<MockState>>,
    account_id: String,
    namespace_id: String,
    token: String,
}

impl KvMock {
    fn new(account: &str, namespace: &str, token: &str) -> (Self, Arc<Mutex<MockState>>) {
        let state = Arc::new(Mutex::new(MockState::default()));
        (
            Self {
                state: state.clone(),
                account_id: account.to_string(),
                namespace_id: namespace.to_string(),
                token: token.to_string(),
            },
            state,
        )
    }

    fn handle(&self, req: Request<Buffer>) -> Result<Response<HttpBody>> {
        let (parts, body) = req.into_parts();
        let expected_authorization = format!("Bearer {}", self.token);
        let authorization = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        if authorization.as_deref() != Some(expected_authorization.as_str()) {
            return Err(Error::new(
                ErrorKind::Unexpected,
                "missing or unexpected Cloudflare KV authorization header",
            ));
        }

        let expected_prefix = format!(
            "/client/v4/accounts/{}/storage/kv/namespaces/{}",
            self.account_id, self.namespace_id
        );
        let rest = parts
            .uri
            .path()
            .strip_prefix(&expected_prefix)
            .ok_or_else(|| {
                Error::new(
                    ErrorKind::Unexpected,
                    format!("unexpected Cloudflare KV path: {}", parts.uri.path()),
                )
            })?;

        let mut state = self.state.lock().expect("KV mock state lock");
        state.requests.push(RequestRecord {
            method: parts.method.clone(),
            uri: parts.uri.to_string(),
            authorization,
        });

        let response = if parts.method == Method::GET && rest == "/keys" {
            let query = parse_query(parts.uri.query());
            let prefix = query.get("prefix").cloned().unwrap_or_default();
            let limit = query
                .get("limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1000);
            let cursor = query
                .get("cursor")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0);
            let matching: Vec<_> = state
                .entries
                .iter()
                .filter(|(name, _)| name.starts_with(&prefix))
                .collect();
            let page: Vec<_> = matching
                .iter()
                .skip(cursor)
                .take(limit)
                .map(|(name, entry)| {
                    json!({
                        "name": name,
                        "metadata": entry.metadata.clone(),
                    })
                })
                .collect();
            let next = cursor + page.len();
            let next_cursor = if next < matching.len() {
                next.to_string()
            } else {
                String::new()
            };
            respond_json(
                StatusCode::OK,
                json!({
                    "success": true,
                    "result": page,
                    "result_info": {"cursor": next_cursor},
                }),
            )?
        } else if parts.method == Method::POST && rest == "/bulk/delete" {
            let keys: Vec<String> = serde_json::from_slice(&body.to_bytes()).map_err(|err| {
                Error::new(ErrorKind::Unexpected, "invalid delete keys").set_source(err)
            })?;
            let mut deleted = 0usize;
            let mut missing = Vec::new();
            for key in keys {
                if state.entries.remove(&key).is_some() {
                    deleted += 1;
                } else {
                    missing.push(key);
                }
            }
            respond_json(
                StatusCode::OK,
                json!({
                    "success": true,
                    "result": {
                        "successful_key_count": deleted,
                        "unsuccessful_keys": missing,
                    },
                }),
            )?
        } else if parts.method == Method::PUT
            && let Some(raw_key) = rest.strip_prefix("/values/")
        {
            let key = percent_decode_path(raw_key);
            let content_type = parts
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| Error::new(ErrorKind::Unexpected, "missing content type"))?;
            let parts = parse_multipart(content_type, &body.to_bytes())?;
            let value = parts
                .get("value")
                .cloned()
                .ok_or_else(|| Error::new(ErrorKind::Unexpected, "missing KV value part"))?;
            let metadata_bytes = parts
                .get("metadata")
                .ok_or_else(|| Error::new(ErrorKind::Unexpected, "missing KV metadata part"))?;
            let metadata: Value = serde_json::from_slice(metadata_bytes).map_err(|err| {
                Error::new(ErrorKind::Unexpected, "invalid KV metadata").set_source(err)
            })?;
            let ttl = parts
                .get("expiration_ttl")
                .map(|bytes| {
                    String::from_utf8(bytes.clone())
                        .map_err(|_| Error::new(ErrorKind::Unexpected, "invalid expiration_ttl"))
                })
                .transpose()?;
            state.write_ttls.push(ttl);
            state.entries.insert(key, StoredEntry { value, metadata });
            respond_json(
                StatusCode::OK,
                json!({"success": true, "result": null, "errors": []}),
            )?
        } else if parts.method == Method::GET
            && let Some(raw_key) = rest.strip_prefix("/metadata/")
        {
            let key = percent_decode_path(raw_key);
            match state.entries.get(&key) {
                Some(entry) => respond_json(
                    StatusCode::OK,
                    json!({"success": true, "result": entry.metadata, "errors": []}),
                )?,
                None => respond_json(
                    StatusCode::NOT_FOUND,
                    json!({"success": false, "result": null, "errors": [{"code": 10009}]}),
                )?,
            }
        } else if parts.method == Method::GET
            && let Some(raw_key) = rest.strip_prefix("/values/")
        {
            let key = percent_decode_path(raw_key);
            match state.entries.get(&key) {
                Some(entry) => respond(StatusCode::OK, entry.value.clone())?,
                None => respond_json(
                    StatusCode::NOT_FOUND,
                    json!({"success": false, "result": null, "errors": [{"code": 10009}]}),
                )?,
            }
        } else {
            return Err(Error::new(
                ErrorKind::Unexpected,
                format!(
                    "unexpected Cloudflare KV request: {} {}",
                    parts.method, parts.uri
                ),
            ));
        };

        Ok(response)
    }
}

impl HttpTransport for KvMock {
    async fn fetch(&self, req: Request<Buffer>) -> Result<Response<HttpBody>> {
        self.handle(req)
    }
}

fn parse_query(query: Option<&str>) -> BTreeMap<String, String> {
    query
        .unwrap_or_default()
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode_path(key), percent_decode_path(value))
        })
        .collect()
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn parse_multipart(content_type: &str, body: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    let boundary = content_type
        .split(';')
        .find_map(|part| part.trim().strip_prefix("boundary="))
        .map(|boundary| boundary.trim_matches('"'))
        .ok_or_else(|| Error::new(ErrorKind::Unexpected, "missing multipart boundary"))?;
    let delimiter = format!("--{boundary}");
    let delimiter = delimiter.as_bytes();

    let mut parts = BTreeMap::new();
    let mut cursor = 0;
    while let Some(offset) = find_subslice(&body[cursor..], delimiter) {
        let after_boundary = cursor + offset + delimiter.len();
        if body[after_boundary..].starts_with(b"--") {
            break;
        }
        let content_start = if body[after_boundary..].starts_with(b"\r\n") {
            after_boundary + 2
        } else {
            return Err(Error::new(
                ErrorKind::Unexpected,
                "malformed multipart delimiter",
            ));
        };
        let next = find_subslice(&body[content_start..], delimiter)
            .map(|next| content_start + next)
            .ok_or_else(|| Error::new(ErrorKind::Unexpected, "unterminated multipart part"))?;
        let mut part = &body[content_start..next];
        if let Some(stripped) = part.strip_suffix(b"\r\n") {
            part = stripped;
        }
        let header_end = find_subslice(part, b"\r\n\r\n")
            .ok_or_else(|| Error::new(ErrorKind::Unexpected, "multipart part has no headers"))?;
        let headers = std::str::from_utf8(&part[..header_end])
            .map_err(|_| Error::new(ErrorKind::Unexpected, "multipart headers are not UTF-8"))?;
        let content = part[header_end + 4..].to_vec();
        let name = headers
            .lines()
            .find(|line| {
                line.to_ascii_lowercase()
                    .starts_with("content-disposition:")
            })
            .and_then(|line| line.split_once("name=\""))
            .and_then(|(_, rest)| rest.split_once('"'))
            .map(|(name, _)| name.to_string())
            .ok_or_else(|| Error::new(ErrorKind::Unexpected, "multipart part has no name"))?;
        parts.insert(name, content);
        cursor = next;
    }
    Ok(parts)
}

fn respond(status: StatusCode, body: impl Into<Buffer>) -> Result<Response<HttpBody>> {
    let body = body.into();
    let len = body.len() as u64;
    Response::builder()
        .status(status)
        .body(HttpBody::new(stream::iter([Ok(body)]), Some(len)))
        .map_err(|err| Error::new(ErrorKind::Unexpected, format!("mock response: {err}")))
}

fn respond_json(status: StatusCode, value: Value) -> Result<Response<HttpBody>> {
    respond(status, value.to_string())
}

fn local_context(transport: KvMock) -> OperationContext {
    OperationContext::new().with_http_transport(HttpTransporter::new(transport))
}

#[tokio::test]
async fn builder_operator_roundtrip_uses_cloudflare_kv_requests() -> Result<()> {
    let token = "cf-kv-offline-token";
    let (mock, state) = KvMock::new("acc123", "ns456", token);
    let op = Operator::new(
        CloudflareKv::default()
            .api_token(token)
            .account_id("acc123")
            .namespace_id("ns456")
            .root("/prefix/")
            .default_ttl(Duration::from_secs(60)),
    )?
    .with_context(local_context(mock));

    assert_eq!(op.info().scheme(), "cloudflare-kv");
    assert_eq!(op.info().root(), "/prefix/");

    let meta = op.write("dir/file.txt", "hello").await?;
    assert_eq!(meta.content_length(), 5);
    assert_eq!(op.read("dir/file.txt").await?.to_bytes().as_ref(), b"hello");
    assert_eq!(
        op.read_with("dir/file.txt")
            .range(1..4)
            .await?
            .to_bytes()
            .as_ref(),
        b"ell"
    );
    let stat = op.stat("dir/file.txt").await?;
    assert!(stat.is_file());
    assert_eq!(stat.content_length(), 5);
    let etag = stat
        .etag()
        .ok_or_else(|| Error::new(ErrorKind::Unexpected, "missing stat etag"))?
        .to_string();
    assert_eq!(
        op.read_with("dir/file.txt")
            .if_match(&etag)
            .await?
            .to_bytes()
            .as_ref(),
        b"hello"
    );
    let err = op
        .read_with("dir/file.txt")
        .if_match("wrong-etag")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::ConditionNotMatch);

    op.write("dir/file.txt", "hello world").await?;
    assert_eq!(op.stat("dir/file.txt").await?.content_length(), 11);
    assert_eq!(
        op.read("dir/file.txt").await?.to_bytes().as_ref(),
        b"hello world"
    );

    op.write("nested/child.txt", "x").await?;
    assert!(op.stat("nested/").await?.is_dir());
    let entries = op.list_with("nested/").recursive(true).await?;
    assert_eq!(
        entries.iter().map(|entry| entry.path()).collect::<Vec<_>>(),
        vec!["nested/child.txt"]
    );

    op.create_dir("empty/").await?;
    assert!(op.stat("empty/").await?.is_dir());

    op.delete("nested/child.txt").await?;
    assert_eq!(
        op.stat("nested/child.txt").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        op.read("nested/child.txt").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );

    let state = state.lock().expect("KV mock state lock");
    assert!(
        state
            .requests
            .iter()
            .any(|request| request.method == Method::PUT)
    );
    assert!(state.requests.iter().all(|request| {
        request.uri.starts_with(
            "https://api.cloudflare.com/client/v4/accounts/acc123/storage/kv/namespaces/ns456/",
        )
    }));
    assert!(
        state.requests.iter().all(|request| {
            request.authorization.as_deref() == Some("Bearer cf-kv-offline-token")
        })
    );
    assert_eq!(state.write_ttls, vec![Some("60".to_string()); 4]);
    assert!(state.entries.contains_key("prefix/empty/"));
    assert!(state.entries["prefix/empty/"].metadata["is_dir"] == json!(true));
    assert!(state.entries.contains_key("prefix/dir/file.txt"));
    assert!(!state.entries.contains_key("prefix/nested/child.txt"));
    Ok(())
}

#[tokio::test]
async fn from_iter_accepts_all_sample_settings() -> Result<()> {
    let token = "cf-kv-env-token";
    let (mock, state) = KvMock::new("acc-env", "ns-env", token);
    let config = [
        ("api_token", token),
        ("account_id", "acc-env"),
        ("namespace_id", "ns-env"),
        ("root", "/tests/"),
        ("default_ttl", "60s"),
    ]
    .map(|(key, value)| (key.to_string(), value.to_string()));
    let op = Operator::from_iter::<CloudflareKv>(config)?.with_context(local_context(mock));

    assert_eq!(op.info().scheme(), "cloudflare-kv");
    assert_eq!(op.info().root(), "/tests/");
    op.write("path/to/value", "stored").await?;
    assert_eq!(
        op.read("path/to/value").await?.to_bytes().as_ref(),
        b"stored"
    );

    let state = state.lock().expect("KV mock state lock");
    assert_eq!(state.write_ttls, vec![Some("60".to_string())]);
    assert!(state.entries.contains_key("tests/path/to/value"));
    Ok(())
}

#[tokio::test]
async fn stored_key_uses_absolute_path_for_normalized_and_non_normalized_roots() -> Result<()> {
    let token = "cf-kv-root-token";
    for (configured, expected_root) in [
        ("/opendal-tests/", "/opendal-tests/"),
        ("/opendal-tests", "/opendal-tests/"),
        ("opendal-tests", "/opendal-tests/"),
    ] {
        let (mock, state) = KvMock::new("acc-root", "ns-root", token);
        let op = Operator::new(
            CloudflareKv::default()
                .api_token(token)
                .account_id("acc-root")
                .namespace_id("ns-root")
                .root(configured),
        )?
        .with_context(local_context(mock));

        assert_eq!(op.info().root(), expected_root, "configured {configured}");
        let stored_key = opendal_core::raw::build_absolute_path(&op.info().root(), "probe.txt");
        assert_eq!(stored_key, "opendal-tests/probe.txt");
        op.write("probe.txt", "value").await?;

        let state = state.lock().expect("KV mock state lock");
        assert!(state.entries.contains_key(&stored_key));
        assert!(state.requests.iter().any(|request| {
            request.method == Method::PUT
                && request.uri.ends_with("/values/opendal-tests/probe.txt")
        }));
    }
    Ok(())
}
