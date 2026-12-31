use axum::{http::StatusCode, response::{Html, IntoResponse, Response}};

/// `?` works on internal errors (answered with a plain 500 page) and on a ready-made response.
pub enum AppError {
    Internal(Box<dyn std::error::Error + Send + Sync>),
    Reply(Box<Response>),
}
pub type Result<T = Response> = std::result::Result<T, AppError>;

macro_rules! internal {
    ($($error:ty),*) => { $(impl From<$error> for AppError {
        fn from(e: $error) -> Self { Self::Internal(Box::new(e)) }
    })* };
}
internal!(sqlx::Error, askama::Error, std::io::Error, tokio::task::JoinError);
impl From<Response> for AppError {
    fn from(r: Response) -> Self { Self::Reply(Box::new(r)) }
}
impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        match self {
            Self::Reply(r) => *r,
            Self::Internal(e) => {
                tracing::error!("{e}");
                let page = "<!DOCTYPE html><title>Error</title><p>There is a problem right now. Please check back later.</p>";
                (StatusCode::INTERNAL_SERVER_ERROR, Html(page)).into_response()
            }
        }
    }
}
