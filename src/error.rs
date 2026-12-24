use std::time::Duration;

use serde::Deserialize;

/// The crate's result type.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// Meta answered with an error object.
    #[error("WhatsApp API error {}: {}", .0.code, .0.message)]
    Api(Box<ApiError>),
    /// The request did not reach Meta, or the answer did not arrive. URLs are stripped.
    #[error("transport error: {0}")]
    Transport(String),
    /// Meta's answer could not be decoded.
    #[error("unexpected response: {0}")]
    Decode(String),
    /// The message or setting breaks one of Meta's documented rules; nothing was sent.
    #[error("invalid input: {0}")]
    Invalid(String),
    /// A client setting is missing.
    #[error("not configured: {0}")]
    NotConfigured(&'static str),
    /// No phone number is registered under this name.
    #[error("unknown phone number name: {0}")]
    UnknownNumber(String),
    /// A shared store (Redis, SQL) failed. Connection details are stripped.
    #[error("store error: {0}")]
    Store(String),
}

impl Error {
    /// Meta's error code, if this is an API error.
    pub fn code(&self) -> Option<i64> {
        match self {
            Self::Api(error) => Some(error.code),
            _ => None,
        }
    }

    /// The API error, if this is one.
    pub fn api(&self) -> Option<&ApiError> {
        match self {
            Self::Api(error) => Some(error.as_ref()),
            _ => None,
        }
    }

    /// Whether trying again later can succeed (rate limits, throttling, Meta's 5xx, timeouts).
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Api(error) => error.is_retryable(),
            Self::Transport(_) => true,
            _ => false,
        }
    }

    pub(crate) fn transport(error: &reqwest::Error) -> Self {
        // Only a short description: no URL (it holds ids), no headers (they hold the token).
        Self::Transport(strip(error))
    }
}

fn strip(error: &reqwest::Error) -> String {
    let mut text = if error.is_timeout() {
        "timed out".to_owned()
    } else if error.is_connect() {
        "could not connect".to_owned()
    } else {
        "request failed".to_owned()
    };
    if let Some(status) = error.status() {
        text.push_str(&format!(" (HTTP {status})"));
    }
    text
}

/// An error object from the Graph API.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct ApiError {
    /// The error message.
    #[serde(default)]
    pub message: String,
    /// The error type, such as `OAuthException`.
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    /// The error code.
    #[serde(default)]
    pub code: i64,
    /// The sub-code.
    #[serde(default)]
    pub error_subcode: Option<i64>,
    /// Extra detail from `error_data.details`.
    #[serde(default)]
    pub details: Option<String>,
    /// The trace id, for Meta support.
    #[serde(default)]
    pub fbtrace_id: Option<String>,
    /// The HTTP status.
    #[serde(skip)]
    pub http_status: u16,
    /// The `Retry-After` header, when Meta sent one.
    #[serde(skip)]
    pub retry_after: Option<Duration>,
}

impl ApiError {
    /// A new error, for tests and fakes.
    pub fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            kind: None,
            code,
            error_subcode: None,
            details: None,
            fbtrace_id: None,
            http_status: 400,
            retry_after: None,
        }
    }

    /// Set the HTTP status.
    #[must_use]
    pub fn with_status(mut self, status: u16) -> Self {
        self.http_status = status;
        self
    }

    /// Too many calls: app (4), account (80007), throughput (130429), spam rate (131048) or pair
    /// rate (131056, too many messages to one customer).
    pub fn is_rate_limit(&self) -> bool {
        matches!(self.code, 4 | 80007 | 130_429 | 131_048 | 131_056) || self.http_status == 429
    }

    /// The access token is invalid or expired (190).
    pub fn is_invalid_token(&self) -> bool {
        self.code == 190
    }

    /// Permission missing (10, 200-299).
    pub fn is_permission(&self) -> bool {
        self.code == 10 || (200..300).contains(&self.code)
    }

    /// The 24-hour customer service window is closed: send a template instead (131047).
    pub fn is_outside_window(&self) -> bool {
        self.code == 131_047
    }

    /// The recipient can't receive this message (131026), for example not on WhatsApp.
    pub fn is_undeliverable(&self) -> bool {
        self.code == 131_026
    }

    /// The recipient is not in the test number's allowed list (131030).
    pub fn is_recipient_not_allowed(&self) -> bool {
        self.code == 131_030
    }

    /// Meta held back a marketing message to protect engagement: a per-user marketing limit
    /// (131049). Don't retry soon; try that customer again in a day or more.
    pub fn is_frequency_capped(&self) -> bool {
        matches!(self.code, 131_049 | 131_066)
    }

    /// The customer stopped marketing messages (131050). Record the opt-out; never retry.
    pub fn is_marketing_opt_out(&self) -> bool {
        self.code == 131_050
    }

    /// Template problems (132000-132999).
    pub fn is_template(&self) -> bool {
        (132_000..133_000).contains(&self.code)
    }

    /// Whether a later retry can succeed.
    pub fn is_retryable(&self) -> bool {
        self.is_rate_limit() || matches!(self.code, 1 | 2 | 131_000 | 131_016) || self.http_status >= 500
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_codes() {
        assert!(ApiError::new(131_056, "pair").is_rate_limit());
        assert!(ApiError::new(131_056, "pair").is_retryable());
        assert!(ApiError::new(131_047, "window").is_outside_window());
        assert!(!ApiError::new(131_047, "window").is_retryable());
        assert!(ApiError::new(190, "token").is_invalid_token());
        assert!(ApiError::new(132_001, "tpl").is_template());
        assert!(ApiError::new(0, "x").with_status(503).is_retryable());
        assert!(Error::Api(Box::new(ApiError::new(130_429, "t"))).is_retryable());
        assert!(!Error::Invalid("x".into()).is_retryable());
    }
}
