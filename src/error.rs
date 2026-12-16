//! RFC 7807 problem details (`application/problem+json`) and the DB-error mapping from docs/spec/api.md §0.1.
//! Every handler returns `Result<T, AppError>`; `?` converts `sqlx::Error` and `anyhow::Error`.

use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::Serialize;
use serde_json::Value;

use crate::models::Attrs;

/// Serialized in this key order; `None` fields are omitted.
#[derive(Debug, Clone, Serialize)]
pub struct Problem {
    #[serde(rename = "type")]
    pub type_: String,
    pub title: String,
    pub status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub errors: Option<Value>,
}

impl Problem {
    pub fn new(status: StatusCode) -> Self {
        let title = match status {
            StatusCode::UNPROCESSABLE_ENTITY => "Unprocessable Content",
            s => s.canonical_reason().unwrap_or("Error"),
        };
        Self { type_: "about:blank".into(), title: title.into(), status: status.as_u16(), detail: None, instance: None, errors: None }
    }

    pub fn typed(mut self, anchor: &str) -> Self {
        self.type_ = format!("/problem_details#{anchor}");
        self
    }

    pub fn detail(mut self, d: impl Into<String>) -> Self {
        self.detail = Some(d.into());
        self
    }

    pub fn instance(mut self, i: impl Into<String>) -> Self {
        self.instance = Some(i.into());
        self
    }

    pub fn errors(mut self, e: Value) -> Self {
        self.errors = Some(e);
        self
    }
}

#[derive(Debug)]
pub struct AppError {
    pub problem: Problem,
    /// Internal cause, logged but never sent.
    pub source: Option<anyhow::Error>,
}

pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(problem: Problem) -> Self {
        Self { problem, source: None }
    }

    /// `{"type":"about:blank","title":"Not Found","status":404}`
    pub fn not_found() -> Self {
        Self::new(Problem::new(StatusCode::NOT_FOUND))
    }

    /// 422 `/problem_details#<anchor>` with `detail: "Validation failed."` and an `errors` hash.
    pub fn validation(anchor: &str, instance: &str, errors: Value) -> Self {
        Self::new(Problem::new(StatusCode::UNPROCESSABLE_ENTITY).typed(anchor).detail("Validation failed.").instance(instance).errors(errors))
    }

    pub fn unauthorized() -> Self {
        Self::new(Problem::new(StatusCode::UNAUTHORIZED))
    }

    pub fn internal(e: impl Into<anyhow::Error>) -> Self {
        Self { problem: Problem::new(StatusCode::INTERNAL_SERVER_ERROR), source: Some(e.into()) }
    }

    pub fn instance(mut self, i: impl Into<String>) -> Self {
        self.problem.instance = Some(i.into());
        self
    }

    /// Map a DB error. `payload` (the attrs being written) supplies the offending value/key for messages.
    pub fn from_db(err: sqlx::Error, payload: Option<&Attrs>) -> Self {
        let sqlx::Error::Database(db) = &err else {
            return match err {
                sqlx::Error::RowNotFound => Self::not_found(),
                other => Self::internal(other),
            };
        };
        let msg = db.message().to_owned();
        let value_of = |key: &str| {
            payload.and_then(|p| p.get(key)).map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned)).unwrap_or_default()
        };
        if db.is_unique_violation() {
            let key = msg.rsplit_once(": ").map(|(_, c)| c).and_then(|c| c.split(',').next()).and_then(|c| c.trim().rsplit('.').next()).unwrap_or("value").to_owned();
            let detail = format!("{} must be unique. Please use a value other than \"{}\".", capitalize(&key), value_of(&key));
            return Self::new(Problem::new(StatusCode::CONFLICT).typed("duplicate_value").detail(detail));
        }
        if db.is_foreign_key_violation() {
            let key = payload
                .and_then(|p| p.iter().find(|(k, v)| k.ends_with("_id") && !v.is_null()).map(|(k, _)| k.clone()))
                .unwrap_or_else(|| "foreign key".into());
            let detail = format!("Invalid `{key}` value: {}. Does not exist.", value_of(&key));
            return Self::new(Problem::new(StatusCode::UNPROCESSABLE_ENTITY).typed("invalid_foreign_key").detail(detail));
        }
        if db.is_check_violation() {
            // "CHECK constraint failed: kind IN ('a','b')"
            let expr = msg.split_once(": ").map_or("", |(_, e)| e);
            let key = expr.split_whitespace().next().unwrap_or("value").trim_matches('"').to_owned();
            let allowed: Vec<&str> = expr.split('\'').skip(1).step_by(2).collect();
            let list = match allowed.as_slice() {
                [] => String::new(),
                [only] => (*only).to_owned(),
                [init @ .., last] => format!("{}, or {last}", init.join(", ")),
            };
            let detail = format!("Invalid value for {key}: \"{}\". Use: {list}.", value_of(&key));
            return Self::new(Problem::new(StatusCode::UNPROCESSABLE_ENTITY).typed("invalid_enum").detail(detail));
        }
        if db.kind() == sqlx::error::ErrorKind::NotNullViolation {
            let key = msg.rsplit('.').next().unwrap_or("value").to_owned();
            return Self::new(Problem::new(StatusCode::UNPROCESSABLE_ENTITY).typed("invalid_value").detail(format!("{} must be filled.", capitalize(&key))));
        }
        Self::internal(err)
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

impl From<sqlx::Error> for AppError {
    fn from(e: sqlx::Error) -> Self {
        Self::from_db(e, None)
    }
}

impl From<anyhow::Error> for AppError {
    fn from(e: anyhow::Error) -> Self {
        Self::internal(e)
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        if let Some(src) = &self.source {
            tracing::error!(error = %src, "request failed");
        }
        let status = StatusCode::from_u16(self.problem.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        let mut res = (status, Json(self.problem)).into_response();
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/problem+json"));
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn problem_omits_nones_and_keeps_order() {
        let p = serde_json::to_string(&Problem::new(StatusCode::NOT_FOUND)).unwrap();
        assert_eq!(p, r#"{"type":"about:blank","title":"Not Found","status":404}"#);
    }
}
