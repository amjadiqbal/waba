//! Upload, look up, download and delete media.
//!
//! ```no_run
//! # async fn run(client: waba::Client) -> waba::Result<()> {
//! let id = client.media().upload(std::fs::read("invoice.pdf").unwrap(), "application/pdf", "invoice.pdf").await?;
//! client.send("+15550001111", waba::Message::document_id(id).filename("invoice.pdf")).await?;
//! # Ok(()) }
//! ```

use bytes::Bytes;
use serde::Deserialize;

use crate::client::{Body, Client, Method};
use crate::error::{Error, Result};

/// The largest file Meta accepts (documents, 100 MB).
pub const MAX_UPLOAD_BYTES: usize = 100 * 1024 * 1024;

/// Media calls for one client.
#[derive(Debug, Clone, Copy)]
pub struct Media<'a> {
    client: &'a Client,
}

/// What Meta knows about an uploaded file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct MediaInfo {
    /// The media id.
    pub id: String,
    /// A short-lived download URL (about five minutes) that needs the access token.
    pub url: String,
    /// The MIME type.
    #[serde(default)]
    pub mime_type: String,
    /// SHA-256 of the file.
    #[serde(default)]
    pub sha256: String,
    /// Size in bytes.
    #[serde(default, deserialize_with = "size")]
    pub file_size: u64,
}

fn size<'de, D: serde::Deserializer<'de>>(deserializer: D) -> std::result::Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Size {
        Number(u64),
        Text(String),
    }
    Ok(match Size::deserialize(deserializer)? {
        Size::Number(number) => number,
        Size::Text(text) => text.parse().unwrap_or_default(),
    })
}

impl<'a> Media<'a> {
    pub(crate) fn new(client: &'a Client) -> Self {
        Self { client }
    }

    /// Upload a file and return its media id (valid for 30 days).
    pub async fn upload(&self, file: impl Into<Bytes>, mime_type: &str, filename: &str) -> Result<String> {
        let file = file.into();
        if file.is_empty() {
            return Err(Error::Invalid("the file is empty".into()));
        }
        if file.len() > MAX_UPLOAD_BYTES {
            return Err(Error::Invalid(format!("{} bytes; Meta accepts at most 100 MB", file.len())));
        }
        let body = Body::Upload { file, mime: mime_type.to_owned(), filename: filename.to_owned() };
        let value = self.client.json(Method::Post, &self.client.node_path("media"), body).await?;
        value
            .get("id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Error::Decode("no media id in the answer".into()))
    }

    /// Look up a media id, including inbound media from webhooks.
    pub async fn info(&self, media_id: &str) -> Result<MediaInfo> {
        let value = self.client.get(media_id).await?;
        serde_json::from_value(value).map_err(|error| Error::Decode(error.to_string()))
    }

    /// Download a media id's bytes (looks up the URL, then fetches it with the token).
    pub async fn download(&self, media_id: &str) -> Result<(MediaInfo, Bytes)> {
        let info = self.info(media_id).await?;
        let response = self.client.raw(Method::Get, &info.url, Body::None).await?;
        Ok((info, response.body))
    }

    /// Delete an uploaded file.
    pub async fn delete(&self, media_id: &str) -> Result<()> {
        self.client.delete(media_id).await.map(drop)
    }
}
