// SPDX-License-Identifier: MPL-2.0

//! Messages the bot sends: text, embeds and buttons.

use serde_json::{Map, Value, json};

/// A message, built up from its parts.
///
/// ```
/// use tinysdk_discord::{Button, Embed, Message};
///
/// let message = Message::text("Frieren is in")
///     .embed(Embed::new().title("Frieren").url("https://media.example/title/1"))
///     .button(Button::link("Watch", "https://media.example/title/1"));
/// ```
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Message {
    pub content: Option<String>,
    pub embeds: Vec<Embed>,
    pub buttons: Vec<Button>,
    pub(crate) select: Option<Value>,
}

impl Message {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn text(content: impl Into<String>) -> Self {
        Self { content: Some(content.into()), ..Self::default() }
    }

    pub fn content(mut self, content: impl Into<String>) -> Self {
        self.content = Some(content.into());
        self
    }

    pub fn embed(mut self, embed: Embed) -> Self {
        self.embeds.push(embed);
        self
    }

    /// Adds a button. They're laid out five to a row.
    pub fn button(mut self, button: Button) -> Self {
        self.buttons.push(button);
        self
    }

    pub fn buttons(mut self, buttons: impl IntoIterator<Item = Button>) -> Self {
        self.buttons.extend(buttons);
        self
    }

    /// The message as Discord takes it. Mentions in it never ping anyone, since titles and names
    /// come from other people.
    pub fn to_json(&self, private: bool) -> Value {
        let mut rows: Vec<Value> = self
            .buttons
            .chunks(5)
            .map(|row| json!({ "type": 1, "components": row.iter().map(Button::to_json).collect::<Vec<_>>() }))
            .collect();
        if let Some(select) = &self.select {
            rows.push(json!({ "type": 1, "components": [select] }));
        }

        let mut out = Map::new();
        out.insert("content".into(), json!(self.content.clone().unwrap_or_default()));
        out.insert("embeds".into(), Value::Array(self.embeds.iter().map(Embed::to_json).collect()));
        out.insert("components".into(), Value::Array(rows));
        out.insert("allowed_mentions".into(), json!({ "parse": [] }));
        if private {
            out.insert("flags".into(), json!(64));
        }
        Value::Object(out)
    }
}

impl From<&str> for Message {
    fn from(content: &str) -> Self {
        Message::text(content)
    }
}

impl From<String> for Message {
    fn from(content: String) -> Self {
        Message::text(content)
    }
}

impl From<Embed> for Message {
    fn from(embed: Embed) -> Self {
        Message::new().embed(embed)
    }
}

/// A card with a title, text, pictures and fields.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Embed {
    pub title: Option<String>,
    pub url: Option<String>,
    pub description: Option<String>,
    pub color: Option<u32>,
    pub thumbnail: Option<String>,
    pub image: Option<String>,
    pub fields: Vec<(String, String, bool)>,
    pub footer: Option<String>,
}

impl Embed {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(cut(title.into(), 256));
        self
    }

    /// Where the title leads.
    pub fn url(mut self, url: impl Into<String>) -> Self {
        self.url = Some(url.into());
        self
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(cut(description.into(), 4096));
        self
    }

    /// The stripe down its side, like `0x5865F2`.
    pub fn color(mut self, color: u32) -> Self {
        self.color = Some(color);
        self
    }

    /// A small picture in the corner, like a poster.
    pub fn thumbnail(mut self, url: impl Into<String>) -> Self {
        self.thumbnail = Some(url.into());
        self
    }

    /// A large picture under the text.
    pub fn image(mut self, url: impl Into<String>) -> Self {
        self.image = Some(url.into());
        self
    }

    /// A field, side by side with the fields around it.
    pub fn field(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.fields.push((cut(name.into(), 256), cut(value.into(), 1024), true));
        self
    }

    /// A field on a line of its own.
    pub fn wide_field(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.fields.push((cut(name.into(), 256), cut(value.into(), 1024), false));
        self
    }

    pub fn footer(mut self, footer: impl Into<String>) -> Self {
        self.footer = Some(cut(footer.into(), 2048));
        self
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        let mut put = |key: &str, value: Option<Value>| {
            if let Some(value) = value {
                out.insert(key.into(), value);
            }
        };
        put("title", self.title.clone().map(Value::from));
        put("url", self.url.clone().map(Value::from));
        put("description", self.description.clone().map(Value::from));
        put("color", self.color.map(Value::from));
        put("thumbnail", self.thumbnail.as_ref().map(|url| json!({ "url": url })));
        put("image", self.image.as_ref().map(|url| json!({ "url": url })));
        put("footer", self.footer.as_ref().map(|text| json!({ "text": text })));
        if !self.fields.is_empty() {
            let fields = self
                .fields
                .iter()
                .map(|(name, value, inline)| json!({ "name": name, "value": value, "inline": inline }));
            out.insert("fields".into(), Value::Array(fields.collect()));
        }
        Value::Object(out)
    }
}

/// How a button looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    Primary = 1,
    Secondary = 2,
    Success = 3,
    Danger = 4,
}

/// A button. Pressing one with an ID goes to [`Handler::button`](crate::Handler::button); one
/// with a link opens it.
#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub label: String,
    pub id: Option<String>,
    pub url: Option<String>,
    pub style: ButtonStyle,
    pub disabled: bool,
}

impl Button {
    /// A button whose `id` comes back to the bot when it's pressed, up to 100 characters, like
    /// `approve:12`.
    pub fn new(id: impl Into<String>, label: impl Into<String>) -> Self {
        let label = cut(label.into(), 80);
        Self { label, id: Some(id.into()), url: None, style: ButtonStyle::Secondary, disabled: false }
    }

    pub fn link(label: impl Into<String>, url: impl Into<String>) -> Self {
        let label = cut(label.into(), 80);
        Self { label, id: None, url: Some(url.into()), style: ButtonStyle::Secondary, disabled: false }
    }

    pub fn primary(mut self) -> Self {
        self.style = ButtonStyle::Primary;
        self
    }

    pub fn success(mut self) -> Self {
        self.style = ButtonStyle::Success;
        self
    }

    pub fn danger(mut self) -> Self {
        self.style = ButtonStyle::Danger;
        self
    }

    pub fn disabled(mut self) -> Self {
        self.disabled = true;
        self
    }

    fn to_json(&self) -> Value {
        match (&self.url, &self.id) {
            (Some(url), _) => {
                json!({ "type": 2, "style": 5, "label": self.label, "url": url, "disabled": self.disabled })
            },
            (None, id) => json!({
                "type": 2,
                "style": self.style as u8,
                "label": self.label,
                "custom_id": id.clone().unwrap_or_default(),
                "disabled": self.disabled,
            }),
        }
    }
}

/// `text`, cut to `most` characters, ending in an ellipsis when it was longer.
pub(crate) fn cut(text: String, most: usize) -> String {
    if text.chars().count() <= most {
        return text;
    }
    let mut out: String = text.chars().take(most.saturating_sub(1)).collect();
    out.push('…');
    out
}
