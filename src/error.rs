use axum::{
    http::StatusCode,
    response::{Html, IntoResponse, Redirect, Response},
};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("Unauthorized")]
    Unauthorized,
    #[error("Forbidden: {0}")]
    Forbidden(String),
    #[error("Not found: {0}")]
    NotFound(String),
    #[error("Bad request: {0}")]
    BadRequest(String),
    #[error("Conflict: {0}")]
    Conflict(String),
    #[error("Torn API error ({code}): {message}")]
    TornApi { code: i64, message: String },
    #[error("Database error: {0}")]
    Db(#[from] sqlx::Error),
    #[error("Template error: {0}")]
    Template(#[from] askama::Error),
    #[error("Internal error: {0}")]
    Internal(#[from] anyhow::Error),
}

pub type AppResult<T> = Result<T, AppError>;

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            AppError::Unauthorized => Redirect::to("/login").into_response(),
            AppError::Forbidden(msg) => (
                StatusCode::FORBIDDEN,
                Html(render_error_page("Access Denied", &msg)),
            )
                .into_response(),
            AppError::NotFound(msg) => (
                StatusCode::NOT_FOUND,
                Html(render_error_page("Not Found", &msg)),
            )
                .into_response(),
            AppError::BadRequest(msg) => (
                StatusCode::BAD_REQUEST,
                Html(render_error_page("Invalid Request", &msg)),
            )
                .into_response(),
            AppError::Conflict(msg) => (
                StatusCode::CONFLICT,
                Html(render_error_page("Conflict", &msg)),
            )
                .into_response(),
            AppError::TornApi { code, message } => (
                StatusCode::BAD_GATEWAY,
                Html(render_error_page(
                    &format!("Torn API Error (Code {code})"),
                    &message,
                )),
            )
                .into_response(),
            AppError::Db(err) => {
                tracing::error!(error = %err, "Database error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Html(render_error_page(
                        "Database Error",
                        "An unexpected database error occurred. Please check server logs.",
                    )),
                )
                    .into_response()
            }
            AppError::Template(err) => {
                tracing::error!(error = %err, "Template render error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Html(render_error_page(
                        "Render Error",
                        "Failed to render page template.",
                    )),
                )
                    .into_response()
            }
            AppError::Internal(err) => {
                tracing::error!(error = %err, "Internal server error");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Html(render_error_page(
                        "Internal Error",
                        "Something went wrong on the server.",
                    )),
                )
                    .into_response()
            }
        }
    }
}

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn render_error_page(title: &str, message: &str) -> String {
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <title>{title} — PT Events</title>
  <link rel="stylesheet" href="/static/css/app.css">
</head>
<body class="app-body">
  <main class="container" style="max-width:640px;margin-top:4rem;">
    <div class="card card-danger">
      <h1 style="margin-top:0;">{title}</h1>
      <p class="muted">{msg}</p>
      <div style="margin-top:1.5rem;display:flex;gap:0.75rem;">
        <a class="btn btn-primary" href="/">Return Home</a>
        <a class="btn btn-ghost" href="javascript:history.back()">Go Back</a>
      </div>
    </div>
  </main>
</body>
</html>"#,
        title = escape_html(title),
        msg = escape_html(message)
    )
}
