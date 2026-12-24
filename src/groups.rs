//! The WhatsApp Groups API (feature `groups`). **Limited availability**: Meta enables it for
//! eligible businesses only; calls fail with a permission error otherwise.
//!
//! ```no_run
//! # async fn run(client: waba::Client) -> waba::Result<()> {
//! let groups = client.groups();
//! let id = groups.create("VIP customers", Some("Early access to sales"), true).await?;
//! let link = groups.invite_link(&id).await?;
//! // Groups can't add people directly: send the link (or a template with a `group_id` parameter).
//! # let _ = link;
//! # Ok(()) }
//! ```

use serde_json::{Value, json};

use crate::client::Client;
use crate::error::{Error, Result};

/// Groups API calls. See the [module docs](self).
#[derive(Debug, Clone, Copy)]
pub struct Groups<'a> {
    client: &'a Client,
}

fn users(list: &[&str]) -> Vec<Value> {
    list.iter()
        .map(|u| {
            if u.trim_start_matches('+').chars().all(|c| c.is_ascii_digit()) {
                json!({ "user": u })
            } else {
                json!({ "user_id": u })
            }
        })
        .collect()
}

impl<'a> Groups<'a> {
    pub(crate) fn new(client: &'a Client) -> Self {
        Self { client }
    }

    /// Create a group; returns its id. `approval` makes join requests wait for you.
    pub async fn create(&self, subject: &str, description: Option<&str>, approval: bool) -> Result<String> {
        if subject.is_empty() || subject.chars().count() > 128 {
            return Err(Error::Invalid("the group subject is 1-128 characters".into()));
        }
        let mut body = json!({
            "messaging_product": "whatsapp",
            "subject": subject,
            "join_approval_mode": if approval { "approval_required" } else { "auto_approve" },
        });
        if let Some(description) = description {
            body["description"] = json!(description);
        }
        let value = self.client.post(&self.client.node_path("groups"), body).await?;
        value.get("id").and_then(Value::as_str).map(str::to_owned).ok_or_else(|| Error::Decode("no group id".into()))
    }

    /// Your groups (raw entries, first page of up to 1024).
    pub async fn list(&self) -> Result<Vec<Value>> {
        let value = self.client.get(&format!("{}?limit=1024", self.client.node_path("groups"))).await?;
        Ok(value.get("data").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// A group's details and participants.
    pub async fn get(&self, group_id: &str) -> Result<Value> {
        let fields =
            "subject,description,suspended,creation_timestamp,participants,total_participant_count,join_approval_mode";
        self.client.get(&format!("{group_id}?fields={fields}")).await
    }

    /// Change the subject or description.
    pub async fn update(&self, group_id: &str, subject: Option<&str>, description: Option<&str>) -> Result<()> {
        let mut body = json!({ "messaging_product": "whatsapp" });
        if let Some(subject) = subject {
            body["subject"] = json!(subject);
        }
        if let Some(description) = description {
            body["description"] = json!(description);
        }
        self.client.post(group_id, body).await.map(drop)
    }

    /// Delete the group.
    pub async fn delete(&self, group_id: &str) -> Result<()> {
        self.client.delete(group_id).await.map(drop)
    }

    /// The invite link.
    pub async fn invite_link(&self, group_id: &str) -> Result<String> {
        let value = self.client.get(&format!("{group_id}/invite_link")).await?;
        value
            .get("invite_link")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Error::Decode("no invite link".into()))
    }

    /// Make a new invite link (the old one stops working).
    pub async fn reset_invite_link(&self, group_id: &str) -> Result<String> {
        let value =
            self.client.post(&format!("{group_id}/invite_link"), json!({ "messaging_product": "whatsapp" })).await?;
        value
            .get("invite_link")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| Error::Decode("no invite link".into()))
    }

    /// Pending join requests (raw).
    pub async fn join_requests(&self, group_id: &str) -> Result<Vec<Value>> {
        let value = self.client.get(&format!("{group_id}/join_requests")).await?;
        Ok(value.get("data").and_then(Value::as_array).cloned().unwrap_or_default())
    }

    /// Approve join requests by id.
    pub async fn approve(&self, group_id: &str, request_ids: &[&str]) -> Result<Value> {
        let body = json!({ "messaging_product": "whatsapp", "join_requests": request_ids });
        self.client.post(&format!("{group_id}/join_requests"), body).await
    }

    /// Reject join requests by id.
    pub async fn reject(&self, group_id: &str, request_ids: &[&str]) -> Result<Value> {
        let body = json!({ "messaging_product": "whatsapp", "join_requests": request_ids });
        self.client.delete_with(&format!("{group_id}/join_requests"), body).await
    }

    /// Remove up to 8 participants (numbers or BSUIDs).
    pub async fn remove(&self, group_id: &str, participants: &[&str]) -> Result<Value> {
        if participants.is_empty() || participants.len() > 8 {
            return Err(Error::Invalid("remove 1-8 participants per call".into()));
        }
        let body = json!({ "messaging_product": "whatsapp", "participants": users(participants) });
        self.client.delete_with(&format!("{group_id}/participants"), body).await
    }
}
