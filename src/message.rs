//! Every message type the Cloud API sends, as typed builders that check Meta's documented limits
//! before anything leaves your server.
//!
//! ```
//! use waba::Message;
//! use waba::message::{Button, Row, Section};
//!
//! let text = Message::text("Hi! Your table is booked.").preview_url(true);
//! let photo = Message::image_url("https://example.com/menu.jpg").caption("Today's menu");
//! let ask = Message::buttons("Confirm your cash-on-delivery order?", [Button::new("yes", "Yes"), Button::new("no", "No")]);
//! let menu = Message::list("What would you like?", "Browse", [Section::new("Pizza", [Row::new("p1", "Margherita")])]);
//! let order = Message::template("order_shipped", "en_US").body_text(["#1042", "TCS"]);
//! # let _ = (text, photo, ask, menu, order);
//! ```

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::error::{Error, Result};

/// A message ready to send. Build one with the constructors below.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    /// What the message is.
    pub kind: Kind,
    /// Quote an earlier message (set with [`Message::reply_to`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

/// The kinds of message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Kind {
    /// Text, up to 4,096 characters.
    Text {
        /// The text.
        body: String,
        /// Show a preview of the first URL.
        preview_url: bool,
    },
    /// An image, video, audio file, document or sticker.
    Media {
        /// Which kind.
        media: MediaKind,
        /// Uploaded id or public link.
        source: MediaSource,
        /// Caption (image, video, document).
        caption: Option<String>,
        /// File name shown for documents.
        filename: Option<String>,
    },
    /// A location pin.
    Location {
        /// Latitude.
        latitude: f64,
        /// Longitude.
        longitude: f64,
        /// Place name.
        name: Option<String>,
        /// Address.
        address: Option<String>,
    },
    /// One or more contact cards.
    Contacts {
        /// The cards.
        contacts: Vec<Contact>,
    },
    /// A reaction to a message; an empty emoji removes it.
    Reaction {
        /// The message reacted to.
        message_id: String,
        /// The emoji.
        emoji: String,
    },
    /// Buttons, lists, links, flows and location requests.
    Interactive(Interactive),
    /// A pre-approved template, the only kind allowed outside the 24-hour window.
    Template(Template),
}

/// Media kinds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    /// JPEG or PNG, up to 5 MB.
    Image,
    /// MP4 or 3GPP, up to 16 MB.
    Video,
    /// AAC, AMR, MP3, MP4 audio or OGG (Opus), up to 16 MB.
    Audio,
    /// Any document, up to 100 MB.
    Document,
    /// WebP sticker.
    Sticker,
}

impl MediaKind {
    /// The API's name for it.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Document => "document",
            Self::Sticker => "sticker",
        }
    }
}

/// Where the media comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaSource {
    /// An id from [`crate::media::Media::upload`]; faster and reusable for 30 days.
    Id(String),
    /// A public HTTPS link Meta downloads.
    Link(String),
}

/// A contact card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Contact {
    /// Full name as shown.
    pub formatted_name: String,
    /// First name.
    pub first_name: Option<String>,
    /// Phone numbers.
    pub phones: Vec<String>,
    /// Email addresses.
    pub emails: Vec<String>,
}

impl Contact {
    /// A contact with a name and one phone number.
    pub fn new(name: impl Into<String>, phone: impl Into<String>) -> Self {
        Self { formatted_name: name.into(), first_name: None, phones: vec![phone.into()], emails: Vec::new() }
    }

    /// Add an email address.
    #[must_use]
    pub fn email(mut self, email: impl Into<String>) -> Self {
        self.emails.push(email.into());
        self
    }
}

/// An interactive message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Interactive {
    /// Optional header.
    pub header: Option<Header>,
    /// Body text, up to 1,024 characters (not used by location requests' header).
    pub body: String,
    /// Footer, up to 60 characters.
    pub footer: Option<String>,
    /// What the customer can do.
    pub action: Action,
}

/// An interactive header.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Header {
    /// Text, up to 60 characters.
    Text(String),
    /// An image.
    Image(MediaSource),
    /// A video.
    Video(MediaSource),
    /// A document.
    Document(MediaSource),
}

/// A reply button: id up to 256 characters, title up to 20.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Button {
    /// Sent back in the webhook when tapped.
    pub id: String,
    /// The label.
    pub title: String,
}

impl Button {
    /// A button.
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self { id: id.into(), title: title.into() }
    }
}

/// A list section: up to 10 sections and 10 rows in total.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Section {
    /// Section title, up to 24 characters (needed with more than one section).
    pub title: Option<String>,
    /// The rows.
    pub rows: Vec<Row>,
}

impl Section {
    /// A titled section.
    pub fn new(title: impl Into<String>, rows: impl IntoIterator<Item = Row>) -> Self {
        Self { title: Some(title.into()), rows: rows.into_iter().collect() }
    }
}

/// A list row: id up to 200 characters, title up to 24, description up to 72.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Row {
    /// Sent back in the webhook when chosen.
    pub id: String,
    /// The title.
    pub title: String,
    /// Optional description.
    pub description: Option<String>,
}

impl Row {
    /// A row.
    pub fn new(id: impl Into<String>, title: impl Into<String>) -> Self {
        Self { id: id.into(), title: title.into(), description: None }
    }

    /// Add a description.
    #[must_use]
    pub fn description(mut self, text: impl Into<String>) -> Self {
        self.description = Some(text.into());
        self
    }
}

/// What an interactive message lets the customer do.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
#[non_exhaustive]
pub enum Action {
    /// Up to three reply buttons.
    Buttons {
        /// The buttons.
        buttons: Vec<Button>,
    },
    /// A list behind a button.
    List {
        /// The button label, up to 20 characters.
        button: String,
        /// The sections.
        sections: Vec<Section>,
    },
    /// One call-to-action link button.
    CtaUrl {
        /// The label, up to 20 characters.
        display_text: String,
        /// The URL.
        url: String,
    },
    /// Open a WhatsApp Flow.
    Flow {
        /// The flow id.
        flow_id: String,
        /// The button label, up to 20 characters.
        cta: String,
        /// Your token, echoed back in the answer.
        flow_token: Option<String>,
        /// First screen, for `navigate` flows.
        screen: Option<String>,
        /// Data for the first screen.
        data: Option<Value>,
        /// Send a draft flow (testing).
        draft: bool,
    },
    /// Ask for the customer's location.
    LocationRequest,
    /// Open your catalog; optionally with this product as the thumbnail.
    Catalog {
        /// The thumbnail product's retailer id.
        thumbnail_product_retailer_id: Option<String>,
    },
    /// One product.
    Product {
        /// The catalog.
        catalog_id: String,
        /// The product's retailer id (your SKU).
        product_retailer_id: String,
    },
    /// Up to 30 products in up to 10 sections; needs a text header.
    ProductList {
        /// The catalog.
        catalog_id: String,
        /// `(section title, retailer ids)`.
        sections: Vec<(String, Vec<String>)>,
    },
}

/// One card of a carousel template.
#[derive(Debug, Clone, PartialEq)]
pub struct CarouselCard {
    header: Value,
    components: Vec<Value>,
}

impl CarouselCard {
    /// A card with an image or video header.
    pub fn new(media: MediaKind, source: &MediaSource) -> Self {
        let kind = media.as_str();
        let mut header = json!({ "type": kind });
        header[kind] = source_value(source);
        Self { header: json!({ "type": "header", "parameters": [header] }), components: Vec::new() }
    }

    /// The card's body variables.
    #[must_use]
    pub fn body_text<I: IntoIterator<Item = S>, S: Into<String>>(mut self, values: I) -> Self {
        self.components.push(json!({ "type": "body", "parameters": text_parameters(values) }));
        self
    }

    /// A quick-reply button payload.
    #[must_use]
    pub fn quick_reply(mut self, index: u8, payload: impl Into<String>) -> Self {
        self.components.push(json!({
            "type": "button", "sub_type": "quick_reply", "index": index.to_string(),
            "parameters": [{ "type": "payload", "payload": payload.into() }],
        }));
        self
    }

    /// A URL button's variable part.
    #[must_use]
    pub fn url(mut self, index: u8, suffix: impl Into<String>) -> Self {
        self.components.push(json!({
            "type": "button", "sub_type": "url", "index": index.to_string(),
            "parameters": [{ "type": "text", "text": suffix.into() }],
        }));
        self
    }

    fn to_value(&self, index: usize) -> Value {
        let mut components = vec![self.header.clone()];
        components.extend(self.components.iter().cloned());
        json!({ "card_index": index, "components": components })
    }
}

/// A template message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Template {
    /// The template name.
    pub name: String,
    /// The language code, such as `en_US`.
    pub language: String,
    /// Raw components; the helpers below build the common ones.
    pub components: Vec<Value>,
}

fn text_parameters<I, S>(values: I) -> Vec<Value>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    values.into_iter().map(|value| json!({ "type": "text", "text": value.into() })).collect()
}

impl Message {
    fn of(kind: Kind) -> Self {
        Self { kind, reply_to: None }
    }

    /// A text message.
    pub fn text(body: impl Into<String>) -> Self {
        Self::of(Kind::Text { body: body.into(), preview_url: false })
    }

    fn media(media: MediaKind, source: MediaSource) -> Self {
        Self::of(Kind::Media { media, source, caption: None, filename: None })
    }

    /// An image from a public link.
    pub fn image_url(link: impl Into<String>) -> Self {
        Self::media(MediaKind::Image, MediaSource::Link(link.into()))
    }

    /// An uploaded image.
    pub fn image_id(id: impl Into<String>) -> Self {
        Self::media(MediaKind::Image, MediaSource::Id(id.into()))
    }

    /// A video from a public link.
    pub fn video_url(link: impl Into<String>) -> Self {
        Self::media(MediaKind::Video, MediaSource::Link(link.into()))
    }

    /// An uploaded video.
    pub fn video_id(id: impl Into<String>) -> Self {
        Self::media(MediaKind::Video, MediaSource::Id(id.into()))
    }

    /// Audio from a public link.
    pub fn audio_url(link: impl Into<String>) -> Self {
        Self::media(MediaKind::Audio, MediaSource::Link(link.into()))
    }

    /// Uploaded audio.
    pub fn audio_id(id: impl Into<String>) -> Self {
        Self::media(MediaKind::Audio, MediaSource::Id(id.into()))
    }

    /// A document from a public link.
    pub fn document_url(link: impl Into<String>) -> Self {
        Self::media(MediaKind::Document, MediaSource::Link(link.into()))
    }

    /// An uploaded document.
    pub fn document_id(id: impl Into<String>) -> Self {
        Self::media(MediaKind::Document, MediaSource::Id(id.into()))
    }

    /// A sticker from a public link.
    pub fn sticker_url(link: impl Into<String>) -> Self {
        Self::media(MediaKind::Sticker, MediaSource::Link(link.into()))
    }

    /// An uploaded sticker.
    pub fn sticker_id(id: impl Into<String>) -> Self {
        Self::media(MediaKind::Sticker, MediaSource::Id(id.into()))
    }

    /// A location pin.
    pub fn location(latitude: f64, longitude: f64) -> Self {
        Self::of(Kind::Location { latitude, longitude, name: None, address: None })
    }

    /// Contact cards.
    pub fn contacts(contacts: impl IntoIterator<Item = Contact>) -> Self {
        Self::of(Kind::Contacts { contacts: contacts.into_iter().collect() })
    }

    /// React to a message with an emoji.
    pub fn reaction(message_id: impl Into<String>, emoji: impl Into<String>) -> Self {
        Self::of(Kind::Reaction { message_id: message_id.into(), emoji: emoji.into() })
    }

    /// Remove your reaction from a message.
    pub fn remove_reaction(message_id: impl Into<String>) -> Self {
        Self::reaction(message_id, "")
    }

    fn interactive(body: impl Into<String>, action: Action) -> Self {
        Self::of(Kind::Interactive(Interactive { header: None, body: body.into(), footer: None, action }))
    }

    /// Up to three reply buttons.
    pub fn buttons(body: impl Into<String>, buttons: impl IntoIterator<Item = Button>) -> Self {
        Self::interactive(body, Action::Buttons { buttons: buttons.into_iter().collect() })
    }

    /// A list menu.
    pub fn list(
        body: impl Into<String>,
        button: impl Into<String>,
        sections: impl IntoIterator<Item = Section>,
    ) -> Self {
        Self::interactive(body, Action::List { button: button.into(), sections: sections.into_iter().collect() })
    }

    /// A call-to-action link button.
    pub fn cta_url(body: impl Into<String>, display_text: impl Into<String>, url: impl Into<String>) -> Self {
        Self::interactive(body, Action::CtaUrl { display_text: display_text.into(), url: url.into() })
    }

    /// Open a published WhatsApp Flow.
    pub fn flow(body: impl Into<String>, flow_id: impl Into<String>, cta: impl Into<String>) -> Self {
        Self::interactive(
            body,
            Action::Flow {
                flow_id: flow_id.into(),
                cta: cta.into(),
                flow_token: None,
                screen: None,
                data: None,
                draft: false,
            },
        )
    }

    /// Ask the customer to share their location.
    pub fn location_request(body: impl Into<String>) -> Self {
        Self::interactive(body, Action::LocationRequest)
    }

    /// A "View catalog" message.
    pub fn catalog(body: impl Into<String>, thumbnail_product_retailer_id: Option<&str>) -> Self {
        Self::interactive(
            body,
            Action::Catalog { thumbnail_product_retailer_id: thumbnail_product_retailer_id.map(str::to_owned) },
        )
    }

    /// One product from a catalog (body optional: pass "").
    pub fn product(
        catalog_id: impl Into<String>,
        product_retailer_id: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self::interactive(
            body,
            Action::Product { catalog_id: catalog_id.into(), product_retailer_id: product_retailer_id.into() },
        )
    }

    /// Several products; `header` is required by Meta.
    pub fn product_list<I, T, P, S>(
        header: impl Into<String>,
        body: impl Into<String>,
        catalog_id: impl Into<String>,
        sections: I,
    ) -> Self
    where
        I: IntoIterator<Item = (T, P)>,
        T: Into<String>,
        P: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let sections = sections
            .into_iter()
            .map(|(title, ids)| (title.into(), ids.into_iter().map(Into::into).collect()))
            .collect();
        Self::interactive(body, Action::ProductList { catalog_id: catalog_id.into(), sections }).header_text(header)
    }

    /// A template.
    pub fn template(name: impl Into<String>, language: impl Into<String>) -> Self {
        Self::of(Kind::Template(Template { name: name.into(), language: language.into(), components: Vec::new() }))
    }

    // ---- modifiers -------------------------------------------------------------------------

    /// Quote an earlier message.
    #[must_use]
    pub fn reply_to(mut self, message_id: impl Into<String>) -> Self {
        self.reply_to = Some(message_id.into());
        self
    }

    /// Text only: show a preview of the first URL.
    #[must_use]
    pub fn preview_url(mut self, enabled: bool) -> Self {
        if let Kind::Text { preview_url, .. } = &mut self.kind {
            *preview_url = enabled;
        }
        self
    }

    /// Image, video or document: a caption.
    #[must_use]
    pub fn caption(mut self, text: impl Into<String>) -> Self {
        if let Kind::Media { caption, .. } = &mut self.kind {
            *caption = Some(text.into());
        }
        self
    }

    /// Document: the file name shown.
    #[must_use]
    pub fn filename(mut self, name: impl Into<String>) -> Self {
        if let Kind::Media { filename, .. } = &mut self.kind {
            *filename = Some(name.into());
        }
        self
    }

    /// Location: name and address.
    #[must_use]
    pub fn place(mut self, place_name: impl Into<String>, place_address: impl Into<String>) -> Self {
        if let Kind::Location { name, address, .. } = &mut self.kind {
            *name = Some(place_name.into());
            *address = Some(place_address.into());
        }
        self
    }

    /// Interactive: a header.
    #[must_use]
    pub fn header(mut self, value: Header) -> Self {
        if let Kind::Interactive(interactive) = &mut self.kind {
            interactive.header = Some(value);
        }
        self
    }

    /// Interactive: a text header.
    #[must_use]
    pub fn header_text(self, text: impl Into<String>) -> Self {
        self.header(Header::Text(text.into()))
    }

    /// Interactive: a footer.
    #[must_use]
    pub fn footer(mut self, text: impl Into<String>) -> Self {
        if let Kind::Interactive(interactive) = &mut self.kind {
            interactive.footer = Some(text.into());
        }
        self
    }

    /// Flow: token, first screen and its data.
    #[must_use]
    pub fn flow_navigate(
        mut self,
        token: impl Into<String>,
        first_screen: impl Into<String>,
        screen_data: Option<Value>,
    ) -> Self {
        if let Kind::Interactive(Interactive { action: Action::Flow { flow_token, screen, data, .. }, .. }) =
            &mut self.kind
        {
            *flow_token = Some(token.into());
            *screen = Some(first_screen.into());
            *data = screen_data;
        }
        self
    }

    /// Flow: send the draft version (for testing).
    #[must_use]
    pub fn flow_draft(mut self) -> Self {
        if let Kind::Interactive(Interactive { action: Action::Flow { draft, .. }, .. }) = &mut self.kind {
            *draft = true;
        }
        self
    }

    /// Template: add a raw component.
    #[must_use]
    pub fn component(mut self, component: Value) -> Self {
        if let Kind::Template(template) = &mut self.kind {
            template.components.push(component);
        }
        self
    }

    /// Template: positional body parameters `{{1}}`, `{{2}}`, …
    #[must_use]
    pub fn body_text<I, S>(self, values: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.component(json!({ "type": "body", "parameters": text_parameters(values) }))
    }

    /// Template: named body parameters `{{order_id}}`.
    #[must_use]
    pub fn body_named<I, K, V>(self, values: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        let parameters: Vec<Value> = values
            .into_iter()
            .map(|(name, value)| json!({ "type": "text", "parameter_name": name.into(), "text": value.into() }))
            .collect();
        self.component(json!({ "type": "body", "parameters": parameters }))
    }

    /// Template: a text header parameter.
    #[must_use]
    pub fn header_param(self, value: impl Into<String>) -> Self {
        self.component(json!({ "type": "header", "parameters": text_parameters([value.into()]) }))
    }

    /// Template: an image, video or document header.
    #[must_use]
    pub fn header_media(self, media: MediaKind, source: &MediaSource) -> Self {
        let mut object = Map::new();
        object.insert("type".into(), json!(media.as_str()));
        object.insert(media.as_str().into(), source_value(source));
        self.component(json!({ "type": "header", "parameters": [Value::Object(object)] }))
    }

    /// Template: the dynamic suffix of URL button `index` (0-based).
    #[must_use]
    pub fn url_button(self, index: u8, suffix: impl Into<String>) -> Self {
        self.component(json!({
            "type": "button", "sub_type": "url", "index": index.to_string(),
            "parameters": [{ "type": "text", "text": suffix.into() }],
        }))
    }

    /// Template: the payload of quick-reply button `index` (0-based).
    #[must_use]
    pub fn quick_reply_button(self, index: u8, payload: impl Into<String>) -> Self {
        self.component(json!({
            "type": "button", "sub_type": "quick_reply", "index": index.to_string(),
            "parameters": [{ "type": "payload", "payload": payload.into() }],
        }))
    }

    /// Template: the code of a one-time-password copy-code button.
    #[must_use]
    pub fn otp_code(self, code: impl Into<String>) -> Self {
        let code = code.into();
        self.body_text([code.clone()]).url_button(0, code)
    }

    /// Fill a copy-code button (coupon, up to 15 characters).
    #[must_use]
    pub fn copy_code_button(self, index: u8, code: impl Into<String>) -> Self {
        self.component(json!({
            "type": "button", "sub_type": "copy_code", "index": index.to_string(),
            "parameters": [{ "type": "coupon_code", "coupon_code": code.into() }],
        }))
    }

    /// Set a limited-time-offer template's expiry (Unix milliseconds).
    #[must_use]
    pub fn offer_expires_at(self, expiration_time_ms: i64) -> Self {
        self.component(json!({
            "type": "limited_time_offer",
            "parameters": [{ "type": "limited_time_offer", "limited_time_offer": { "expiration_time_ms": expiration_time_ms } }],
        }))
    }

    /// Fill a carousel template's cards (2-10, in order).
    #[must_use]
    pub fn carousel(self, cards: impl IntoIterator<Item = CarouselCard>) -> Self {
        let cards: Vec<Value> = cards.into_iter().enumerate().map(|(index, card)| card.to_value(index)).collect();
        self.component(json!({ "type": "carousel", "cards": cards }))
    }

    /// Whether this is a template (allowed outside the 24-hour window).
    pub fn is_template(&self) -> bool {
        matches!(self.kind, Kind::Template(_))
    }

    // ---- validation and payload ------------------------------------------------------------

    /// Check Meta's documented limits. [`crate::Client::send`] calls it for you.
    pub fn validate(&self) -> Result<()> {
        match &self.kind {
            Kind::Text { body, .. } => {
                not_empty("text", body)?;
                max("text", body, 4096)
            }
            Kind::Media { media, source, caption, .. } => {
                match source {
                    MediaSource::Id(value) | MediaSource::Link(value) => not_empty("media id or link", value)?,
                }
                if let Some(caption) = caption {
                    if matches!(media, MediaKind::Audio | MediaKind::Sticker) {
                        return Err(Error::Invalid(format!("{} messages can't have a caption", media.as_str())));
                    }
                    max("caption", caption, 1024)?;
                }
                Ok(())
            }
            Kind::Location { latitude, longitude, .. } => {
                if !(-90.0..=90.0).contains(latitude) || !(-180.0..=180.0).contains(longitude) {
                    return Err(Error::Invalid("latitude or longitude out of range".into()));
                }
                Ok(())
            }
            Kind::Contacts { contacts } => {
                if contacts.is_empty() {
                    return Err(Error::Invalid("at least one contact".into()));
                }
                contacts.iter().try_for_each(|contact| not_empty("contact name", &contact.formatted_name))
            }
            Kind::Reaction { message_id, .. } => not_empty("reaction message id", message_id),
            Kind::Interactive(interactive) => validate_interactive(interactive),
            Kind::Template(template) => {
                not_empty("template name", &template.name)?;
                not_empty("template language", &template.language)
            }
        }
    }

    /// The message's part of the request body (`type` plus its object).
    pub fn to_payload(&self) -> Map<String, Value> {
        let mut map = Map::new();
        let (kind, object) = match &self.kind {
            Kind::Text { body, preview_url } => ("text", json!({ "body": body, "preview_url": preview_url })),
            Kind::Media { media, source, caption, filename } => {
                let mut object = source_value(source);
                if let Some(caption) = caption {
                    object["caption"] = json!(caption);
                }
                if let (MediaKind::Document, Some(filename)) = (media, filename) {
                    object["filename"] = json!(filename);
                }
                (media.as_str(), object)
            }
            Kind::Location { latitude, longitude, name, address } => {
                let mut object = json!({ "latitude": latitude, "longitude": longitude });
                if let Some(name) = name {
                    object["name"] = json!(name);
                }
                if let Some(address) = address {
                    object["address"] = json!(address);
                }
                ("location", object)
            }
            Kind::Contacts { contacts } => ("contacts", Value::Array(contacts.iter().map(contact_value).collect())),
            Kind::Reaction { message_id, emoji } => ("reaction", json!({ "message_id": message_id, "emoji": emoji })),
            Kind::Interactive(interactive) => ("interactive", interactive_value(interactive)),
            Kind::Template(template) => {
                let mut object = json!({ "name": template.name, "language": { "code": template.language } });
                if !template.components.is_empty() {
                    object["components"] = json!(template.components);
                }
                ("template", object)
            }
        };
        map.insert("type".into(), json!(kind));
        map.insert(kind.into(), object);
        map
    }
}

fn not_empty(what: &str, value: &str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(Error::Invalid(format!("{what} is empty")));
    }
    Ok(())
}

fn max(what: &str, value: &str, limit: usize) -> Result<()> {
    let count = value.chars().count();
    if count > limit {
        return Err(Error::Invalid(format!("{what} has {count} characters; Meta allows {limit}")));
    }
    Ok(())
}

fn validate_interactive(interactive: &Interactive) -> Result<()> {
    if !matches!(interactive.action, Action::Product { .. }) {
        not_empty("body", &interactive.body)?;
    }
    max("body", &interactive.body, 1024)?;
    if let Some(footer) = &interactive.footer {
        max("footer", footer, 60)?;
    }
    if let Some(Header::Text(text)) = &interactive.header {
        max("header", text, 60)?;
    }
    match &interactive.action {
        Action::Buttons { buttons } => {
            if buttons.is_empty() || buttons.len() > 3 {
                return Err(Error::Invalid(format!("{} buttons; Meta allows 1 to 3", buttons.len())));
            }
            let mut seen = std::collections::HashSet::new();
            for button in buttons {
                not_empty("button id", &button.id)?;
                max("button id", &button.id, 256)?;
                not_empty("button title", &button.title)?;
                max("button title", &button.title, 20)?;
                if !seen.insert(&button.id) {
                    return Err(Error::Invalid(format!("duplicate button id {}", button.id)));
                }
            }
            Ok(())
        }
        Action::List { button, sections } => {
            not_empty("list button", button)?;
            max("list button", button, 20)?;
            if sections.is_empty() || sections.len() > 10 {
                return Err(Error::Invalid(format!("{} sections; Meta allows 1 to 10", sections.len())));
            }
            let rows: usize = sections.iter().map(|section| section.rows.len()).sum();
            if rows == 0 || rows > 10 {
                return Err(Error::Invalid(format!("{rows} rows; Meta allows 1 to 10 in total")));
            }
            for section in sections {
                match &section.title {
                    Some(title) => max("section title", title, 24)?,
                    None if sections.len() > 1 => {
                        return Err(Error::Invalid("every section needs a title when there are several".into()));
                    }
                    None => {}
                }
                for row in &section.rows {
                    not_empty("row id", &row.id)?;
                    max("row id", &row.id, 200)?;
                    not_empty("row title", &row.title)?;
                    max("row title", &row.title, 24)?;
                    if let Some(description) = &row.description {
                        max("row description", description, 72)?;
                    }
                }
            }
            Ok(())
        }
        Action::CtaUrl { display_text, url } => {
            not_empty("link label", display_text)?;
            max("link label", display_text, 20)?;
            if !url.starts_with("https://") && !url.starts_with("http://") {
                return Err(Error::Invalid("the link must start with http:// or https://".into()));
            }
            Ok(())
        }
        Action::Flow { flow_id, cta, .. } => {
            not_empty("flow id", flow_id)?;
            not_empty("flow button", cta)?;
            max("flow button", cta, 20)
        }
        Action::LocationRequest | Action::Catalog { .. } => Ok(()),
        Action::Product { catalog_id, product_retailer_id } => {
            not_empty("catalog id", catalog_id)?;
            not_empty("product retailer id", product_retailer_id)
        }
        Action::ProductList { catalog_id, sections } => {
            not_empty("catalog id", catalog_id)?;
            if !matches!(&interactive.header, Some(Header::Text(text)) if !text.trim().is_empty()) {
                return Err(Error::Invalid("a product list needs a text header".into()));
            }
            let items: usize = sections.iter().map(|(_, ids)| ids.len()).sum();
            if sections.is_empty() || sections.len() > 10 || items == 0 || items > 30 {
                return Err(Error::Invalid("a product list has 1-10 sections and 1-30 products".into()));
            }
            for (title, _) in sections {
                not_empty("section title", title)?;
                max("section title", title, 24)?;
            }
            Ok(())
        }
    }
}

fn source_value(source: &MediaSource) -> Value {
    match source {
        MediaSource::Id(id) => json!({ "id": id }),
        MediaSource::Link(link) => json!({ "link": link }),
    }
}

fn contact_value(contact: &Contact) -> Value {
    let mut name = json!({ "formatted_name": contact.formatted_name });
    name["first_name"] = json!(contact.first_name.clone().unwrap_or_else(|| contact.formatted_name.clone()));
    json!({
        "name": name,
        "phones": contact.phones.iter().map(|phone| json!({ "phone": phone, "type": "CELL" })).collect::<Vec<_>>(),
        "emails": contact.emails.iter().map(|email| json!({ "email": email, "type": "WORK" })).collect::<Vec<_>>(),
    })
}

fn header_value(header: &Header) -> Value {
    match header {
        Header::Text(text) => json!({ "type": "text", "text": text }),
        Header::Image(source) => json!({ "type": "image", "image": source_value(source) }),
        Header::Video(source) => json!({ "type": "video", "video": source_value(source) }),
        Header::Document(source) => json!({ "type": "document", "document": source_value(source) }),
    }
}

fn interactive_value(interactive: &Interactive) -> Value {
    let (kind, action) = match &interactive.action {
        Action::Buttons { buttons } => (
            "button",
            json!({ "buttons": buttons.iter().map(|b| json!({ "type": "reply", "reply": { "id": b.id, "title": b.title } })).collect::<Vec<_>>() }),
        ),
        Action::List { button, sections } => (
            "list",
            json!({
                "button": button,
                "sections": sections.iter().map(|section| {
                    let mut object = json!({ "rows": section.rows.iter().map(|row| {
                        let mut value = json!({ "id": row.id, "title": row.title });
                        if let Some(description) = &row.description { value["description"] = json!(description); }
                        value
                    }).collect::<Vec<_>>() });
                    if let Some(title) = &section.title { object["title"] = json!(title); }
                    object
                }).collect::<Vec<_>>(),
            }),
        ),
        Action::CtaUrl { display_text, url } => {
            ("cta_url", json!({ "name": "cta_url", "parameters": { "display_text": display_text, "url": url } }))
        }
        Action::Flow { flow_id, cta, flow_token, screen, data, draft } => {
            let mut parameters = json!({
                "flow_message_version": "3",
                "flow_id": flow_id,
                "flow_cta": cta,
                "flow_action": if screen.is_some() { "navigate" } else { "data_exchange" },
            });
            if let Some(token) = flow_token {
                parameters["flow_token"] = json!(token);
            }
            if let Some(screen) = screen {
                let mut payload = json!({ "screen": screen });
                if let Some(data) = data {
                    payload["data"] = data.clone();
                }
                parameters["flow_action_payload"] = payload;
            }
            if *draft {
                parameters["mode"] = json!("draft");
            }
            ("flow", json!({ "name": "flow", "parameters": parameters }))
        }
        Action::LocationRequest => ("location_request_message", json!({ "name": "send_location" })),
        Action::Catalog { thumbnail_product_retailer_id } => {
            let mut action = json!({ "name": "catalog_message" });
            if let Some(id) = thumbnail_product_retailer_id {
                action["parameters"] = json!({ "thumbnail_product_retailer_id": id });
            }
            ("catalog_message", action)
        }
        Action::Product { catalog_id, product_retailer_id } => {
            ("product", json!({ "catalog_id": catalog_id, "product_retailer_id": product_retailer_id }))
        }
        Action::ProductList { catalog_id, sections } => (
            "product_list",
            json!({
                "catalog_id": catalog_id,
                "sections": sections.iter().map(|(title, ids)| json!({
                    "title": title,
                    "product_items": ids.iter().map(|id| json!({ "product_retailer_id": id })).collect::<Vec<_>>(),
                })).collect::<Vec<_>>(),
            }),
        ),
    };
    let mut object = json!({ "type": kind, "action": action });
    if !interactive.body.is_empty() {
        object["body"] = json!({ "text": interactive.body });
    }
    if let Some(header) = &interactive.header {
        object["header"] = header_value(header);
    }
    if let Some(footer) = &interactive.footer {
        object["footer"] = json!({ "text": footer });
    }
    object
}

impl From<&str> for Message {
    fn from(text: &str) -> Self {
        Self::text(text)
    }
}

impl From<String> for Message {
    fn from(text: String) -> Self {
        Self::text(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_payload() {
        let payload = Message::text("hi").preview_url(true).to_payload();
        assert_eq!(Value::Object(payload), json!({ "type": "text", "text": { "body": "hi", "preview_url": true } }));
    }

    #[test]
    fn limits_are_checked() {
        assert!(Message::text("").validate().is_err());
        assert!(Message::text("a".repeat(4097)).validate().is_err());
        assert!(
            Message::buttons(
                "b",
                [Button::new("1", "a"), Button::new("2", "b"), Button::new("3", "c"), Button::new("4", "d")]
            )
            .validate()
            .is_err()
        );
        assert!(Message::buttons("b", [Button::new("1", "a"), Button::new("1", "b")]).validate().is_err());
        assert!(Message::buttons("b", [Button::new("1", "this title is far too long")]).validate().is_err());
        assert!(Message::audio_url("https://x/a.ogg").caption("no").validate().is_err());
        assert!(Message::location(91.0, 0.0).validate().is_err());
        assert!(Message::cta_url("b", "Open", "ftp://x").validate().is_err());
        let rows: Vec<Row> = (0..11).map(|i| Row::new(i.to_string(), "r")).collect();
        assert!(Message::list("b", "Menu", [Section::new("s", rows)]).validate().is_err());
    }

    #[test]
    fn round_trips_through_serde() {
        let message = Message::template("order_shipped", "en_US").body_text(["#1"]).reply_to("wamid.x");
        let json = serde_json::to_string(&message).unwrap();
        assert_eq!(serde_json::from_str::<Message>(&json).unwrap(), message);
    }
}
