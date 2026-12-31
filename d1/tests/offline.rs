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

use futures::stream;
use http::{Method, Request, Response, StatusCode, header};
use opendal_core::{
    Buffer, Error, ErrorKind, HttpBody, HttpTransport, HttpTransporter, OperationContext, Operator,
    Result,
};
use opendal_service_d1::D1;
use serde_json::{Map, Value, json};

#[derive(Clone, Debug)]
struct RequestRecord {
    method: Method,
    path: String,
    authorization: Option<String>,
    sql: String,
    params: Vec<Value>,
}

#[derive(Default)]
struct MockState {
    rows: BTreeMap<String, Vec<u8>>,
    requests: Vec<RequestRecord>,
}

struct D1Mock {
    state: Arc<Mutex<MockState>>,
    expected_account: String,
    expected_database: String,
    expected_token: String,
    value_field: String,
}

impl D1Mock {
    fn new(
        account: &str,
        database: &str,
        token: &str,
        value_field: &str,
    ) -> (Self, Arc<Mutex<MockState>>) {
        let state = Arc::new(Mutex::new(MockState::default()));
        (
            Self {
                state: state.clone(),
                expected_account: account.to_string(),
                expected_database: database.to_string(),
                expected_token: token.to_string(),
                value_field: value_field.to_string(),
            },
            state,
        )
    }

    fn handle(&self, req: Request<Buffer>) -> Result<Response<HttpBody>> {
        let (parts, body) = req.into_parts();
        let expected_path = format!(
            "/client/v4/accounts/{}/d1/database/{}/query",
            self.expected_account, self.expected_database
        );
        if parts.method != Method::POST {
            return Err(Error::new(
                ErrorKind::Unexpected,
                format!("unexpected D1 method: {}", parts.method),
            ));
        }
        if parts.uri.path() != expected_path {
            return Err(Error::new(
                ErrorKind::Unexpected,
                format!("unexpected D1 path: {}", parts.uri.path()),
            ));
        }
        let authorization = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_string);
        let expected_authorization = format!("Bearer {}", self.expected_token);
        if authorization.as_deref() != Some(expected_authorization.as_str()) {
            return Err(Error::new(
                ErrorKind::Unexpected,
                "missing or unexpected D1 authorization header",
            ));
        }

        let payload: Value = serde_json::from_slice(&body.to_bytes()).map_err(|err| {
            Error::new(ErrorKind::Unexpected, "invalid D1 request JSON").set_source(err)
        })?;
        let sql = payload["sql"]
            .as_str()
            .ok_or_else(|| Error::new(ErrorKind::Unexpected, "D1 request is missing sql"))?
            .to_string();
        let params = payload["params"]
            .as_array()
            .ok_or_else(|| Error::new(ErrorKind::Unexpected, "D1 request is missing params"))?
            .clone();

        let mut state = self.state.lock().expect("D1 mock state lock");
        state.requests.push(RequestRecord {
            method: parts.method,
            path: parts.uri.path().to_string(),
            authorization,
            sql: sql.clone(),
            params: params.clone(),
        });

        let rows = if sql.starts_with("SELECT LENGTH(CAST(") {
            let key = params[0]
                .as_str()
                .ok_or_else(|| Error::new(ErrorKind::Unexpected, "D1 key must be a string"))?;
            match state.rows.get(key) {
                Some(value) => vec![json!({"content_length": value.len()})],
                None => Vec::new(),
            }
        } else if sql.starts_with("SELECT ") {
            let key = params[0]
                .as_str()
                .ok_or_else(|| Error::new(ErrorKind::Unexpected, "D1 key must be a string"))?;
            match state.rows.get(key) {
                Some(value) => {
                    let mut row = Map::new();
                    row.insert(self.value_field.clone(), json!(value));
                    vec![Value::Object(row)]
                }
                None => Vec::new(),
            }
        } else if sql.starts_with("INSERT INTO ") {
            let key = params[0]
                .as_str()
                .ok_or_else(|| Error::new(ErrorKind::Unexpected, "D1 key must be a string"))?;
            let value = params[1]
                .as_array()
                .ok_or_else(|| Error::new(ErrorKind::Unexpected, "D1 value must be a byte array"))?
                .iter()
                .map(|item| {
                    item.as_u64()
                        .and_then(|number| u8::try_from(number).ok())
                        .ok_or_else(|| {
                            Error::new(
                                ErrorKind::Unexpected,
                                "D1 value contains a non-byte element",
                            )
                        })
                })
                .collect::<Result<Vec<u8>>>()?;
            state.rows.insert(key.to_string(), value);
            Vec::new()
        } else if sql.starts_with("DELETE FROM ") {
            let key = params[0]
                .as_str()
                .ok_or_else(|| Error::new(ErrorKind::Unexpected, "D1 key must be a string"))?;
            state.rows.remove(key);
            Vec::new()
        } else {
            return Err(Error::new(
                ErrorKind::Unexpected,
                format!("unexpected D1 SQL: {sql}"),
            ));
        };

        let response = json!({
            "success": true,
            "result": [{"results": rows}],
            "errors": [],
        });
        respond(StatusCode::OK, response.to_string())
    }
}

impl HttpTransport for D1Mock {
    async fn fetch(&self, req: Request<Buffer>) -> Result<Response<HttpBody>> {
        self.handle(req)
    }
}

fn respond(status: StatusCode, body: impl Into<Buffer>) -> Result<Response<HttpBody>> {
    let body = body.into();
    let len = body.len() as u64;
    Response::builder()
        .status(status)
        .body(HttpBody::new(stream::iter([Ok(body)]), Some(len)))
        .map_err(|err| Error::new(ErrorKind::Unexpected, format!("mock response: {err}")))
}

fn local_context(transport: D1Mock) -> OperationContext {
    OperationContext::new().with_http_transport(HttpTransporter::new(transport))
}

#[tokio::test]
async fn builder_operator_roundtrip_uses_cloudflare_d1_requests() -> Result<()> {
    let token = "d1-offline-token";
    let (mock, state) = D1Mock::new("acc123", "db456", token, "payload");
    let op = Operator::new(
        D1::default()
            .token(token)
            .account_id("acc123")
            .database_id("db456")
            .table("items")
            .key_field("id")
            .value_field("payload")
            .root("/tenant/"),
    )?
    .with_context(local_context(mock));

    assert_eq!(op.info().scheme(), "d1");
    assert_eq!(op.info().root(), "/tenant/");

    let meta = op.write("hello.txt", "hello").await?;
    assert_eq!(meta.content_length(), 5);
    assert_eq!(op.read("hello.txt").await?.to_bytes().as_ref(), b"hello");
    assert_eq!(
        op.read_with("hello.txt")
            .range(1..4)
            .await?
            .to_bytes()
            .as_ref(),
        b"ell"
    );
    let stat = op.stat("hello.txt").await?;
    assert!(stat.is_file());
    assert_eq!(stat.content_length(), 5);

    op.write("hello.txt", "hello world").await?;
    assert_eq!(op.stat("hello.txt").await?.content_length(), 11);
    assert_eq!(
        op.read("hello.txt").await?.to_bytes().as_ref(),
        b"hello world"
    );

    op.write("empty.txt", "").await?;
    assert_eq!(op.stat("empty.txt").await?.content_length(), 0);
    assert!(op.read("empty.txt").await?.is_empty());

    op.delete("hello.txt").await?;
    assert_eq!(
        op.stat("hello.txt").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    assert_eq!(
        op.read("hello.txt").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );
    op.delete("empty.txt").await?;
    assert_eq!(
        op.stat("empty.txt").await.unwrap_err().kind(),
        ErrorKind::NotFound
    );

    let state = state.lock().expect("D1 mock state lock");
    assert!(state.rows.is_empty());
    assert!(!state.requests.is_empty());
    for request in &state.requests {
        assert_eq!(request.method, Method::POST);
        assert_eq!(
            request.path,
            "/client/v4/accounts/acc123/d1/database/db456/query"
        );
        assert_eq!(
            request.authorization.as_deref(),
            Some("Bearer d1-offline-token")
        );
        assert!(request.sql.contains(r#""items""#), "{}", request.sql);
        assert!(request.sql.contains(r#""id""#), "{}", request.sql);
    }
    assert_eq!(state.requests[0].params[0], json!("tenant/hello.txt"));
    let select_value = state
        .requests
        .iter()
        .find(|request| request.sql.starts_with("SELECT \"payload\""))
        .expect("select value request");
    assert_eq!(
        select_value.sql,
        r#"SELECT "payload" FROM "items" WHERE "id" = ? LIMIT 1"#
    );
    let select_length = state
        .requests
        .iter()
        .find(|request| request.sql.starts_with("SELECT LENGTH(CAST("))
        .expect("select length request");
    assert_eq!(
        select_length.sql,
        r#"SELECT LENGTH(CAST("payload" AS BLOB)) AS "content_length" FROM "items" WHERE "id" = ? LIMIT 1"#
    );
    let upsert = state
        .requests
        .iter()
        .find(|request| request.sql.starts_with("INSERT INTO "))
        .expect("upsert request");
    assert!(
        upsert
            .sql
            .contains(r#"INSERT INTO "items" ("id", "payload")"#)
    );
    assert!(upsert.sql.contains(r#"ON CONFLICT ("id")"#));
    assert!(
        upsert
            .sql
            .contains(r#"DO UPDATE SET "payload" = EXCLUDED."payload""#)
    );
    let delete = state
        .requests
        .iter()
        .find(|request| request.sql.starts_with("DELETE FROM "))
        .expect("delete request");
    assert_eq!(delete.sql, r#"DELETE FROM "items" WHERE "id" = ?"#);
    Ok(())
}

#[tokio::test]
async fn from_iter_accepts_all_sample_settings() -> Result<()> {
    let token = "d1-env-token";
    let (mock, state) = D1Mock::new("acc-env", "db-env", token, "value");
    let config = [
        ("token", token),
        ("account_id", "acc-env"),
        ("database_id", "db-env"),
        ("table", "kv"),
        ("key_field", "key"),
        ("value_field", "value"),
    ]
    .map(|(key, value)| (key.to_string(), value.to_string()));
    let op = Operator::from_iter::<D1>(config)?.with_context(local_context(mock));

    assert_eq!(op.info().scheme(), "d1");
    assert_eq!(op.info().root(), "/");
    op.write("path/to/value", "stored").await?;
    assert_eq!(
        op.read("path/to/value").await?.to_bytes().as_ref(),
        b"stored"
    );

    let state = state.lock().expect("D1 mock state lock");
    assert_eq!(state.requests[0].params[0], json!("path/to/value"));
    assert_eq!(
        state.requests[1].sql,
        r#"SELECT "value" FROM "kv" WHERE "key" = ? LIMIT 1"#
    );
    Ok(())
}

#[tokio::test]
async fn stored_key_uses_absolute_path_for_normalized_and_non_normalized_roots() -> Result<()> {
    let token = "d1-root-token";
    for (configured, expected_root) in [
        ("/opendal-tests/", "/opendal-tests/"),
        ("/opendal-tests", "/opendal-tests/"),
        ("opendal-tests", "/opendal-tests/"),
    ] {
        let (mock, state) = D1Mock::new("acc-root", "db-root", token, "value");
        let op = Operator::new(
            D1::default()
                .token(token)
                .account_id("acc-root")
                .database_id("db-root")
                .table("kv")
                .key_field("key")
                .value_field("value")
                .root(configured),
        )?
        .with_context(local_context(mock));

        assert_eq!(op.info().root(), expected_root, "configured {configured}");
        let stored_key = opendal_core::raw::build_absolute_path(&op.info().root(), "probe.txt");
        assert_eq!(stored_key, "opendal-tests/probe.txt");
        op.write("probe.txt", "value").await?;

        let state = state.lock().expect("D1 mock state lock");
        assert_eq!(state.requests[0].params[0], json!(stored_key));
    }
    Ok(())
}
