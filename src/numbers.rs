//! Several business phone numbers, each with a name.
//!
//! ```
//! # fn run() -> waba::Result<()> {
//! let numbers = waba::Numbers::new()
//!     .add("sales", waba::Client::new("fake-test-token-not-real", "100000000000001")?)
//!     .add("support", waba::Client::new("fake-test-token-not-real", "100000000000002")?);
//! assert_eq!(numbers.get("support")?.phone_number_id(), "100000000000002");
//! assert_eq!(numbers.default_client()?.phone_number_id(), "100000000000001");
//! # Ok(()) }
//! ```

use std::collections::BTreeMap;

use crate::client::Client;
use crate::error::{Error, Result};

/// Named clients. The first one added is the default unless you pick another.
#[derive(Debug, Clone, Default)]
pub struct Numbers {
    clients: BTreeMap<String, Client>,
    default: Option<String>,
}

impl Numbers {
    /// No numbers yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a number.
    #[must_use]
    pub fn add(mut self, name: impl Into<String>, client: Client) -> Self {
        let name = name.into();
        if self.default.is_none() {
            self.default = Some(name.clone());
        }
        self.clients.insert(name, client);
        self
    }

    /// Choose the default number.
    #[must_use]
    pub fn default_to(mut self, name: impl Into<String>) -> Self {
        self.default = Some(name.into());
        self
    }

    /// The client for a name.
    pub fn get(&self, name: &str) -> Result<&Client> {
        self.clients.get(name).ok_or_else(|| Error::UnknownNumber(name.to_owned()))
    }

    /// The default client.
    pub fn default_client(&self) -> Result<&Client> {
        let name = self.default.as_deref().ok_or(Error::NotConfigured("no phone numbers"))?;
        self.get(name)
    }

    /// The client whose phone number id matches, such as the one a webhook was sent to.
    pub fn by_phone_number_id(&self, id: &str) -> Option<&Client> {
        self.clients.values().find(|client| client.phone_number_id() == id)
    }

    /// The names.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.clients.keys().map(String::as_str)
    }

    /// How many numbers.
    pub fn len(&self) -> usize {
        self.clients.len()
    }

    /// Whether there are none.
    pub fn is_empty(&self) -> bool {
        self.clients.is_empty()
    }
}
