// SPDX-License-Identifier: MPL-2.0

//! Testing bots with `cargo test`: a fake Discord on top of tinysdk's
//! [`TestHost`](tinysdk::testing::TestHost), which sends the bot interactions over its gateway
//! connection and answers its HTTP requests.
//!
//! ```ignore
//! let host = TestHost::<Discord>::new();
//! let discord = FakeDiscord::new(&host);
//! host.start(config()).await?;
//! discord.connect().await?;
//!
//! let ada = Person::new("1", "ada");
//! discord.command(&ada, "link", &[]).await?;
//! assert!(discord.last_reply().private());
//! ```

use std::cell::{Cell, RefCell};
use std::time::Duration;

use serde_json::{Value, json};
use tinysdk::Result;
use tinysdk::testing::TestHost;
use tinysdk::websocket::Socket;

use crate::rest::API;

/// The application ID the fake gives the bot.
pub const APPLICATION: &str = "100";

/// A Discord account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: String,
    pub name: String,
}

impl Person {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self { id: id.into(), name: name.into() }
    }
}

/// A request the bot made to Discord's API.
#[derive(Debug, Clone, PartialEq)]
pub struct Sent {
    pub method: String,
    /// The path under the API, like `/channels/2/messages`.
    pub path: String,
    pub body: Value,
}

impl Sent {
    /// The message in it: an interaction answer's `data`, or the body.
    pub fn message(&self) -> &Value {
        match self.body.get("data") {
            Some(data) if self.body.get("type").is_some() => data,
            _ => &self.body,
        }
    }

    /// The answer's type, for answers to interactions: 4 for a new message, 7 to update one, 8
    /// for suggestions.
    pub fn kind(&self) -> Option<u64> {
        self.body["type"].as_u64()
    }

    /// Its text, its embeds' titles, descriptions and fields, one per line.
    pub fn text(&self) -> String {
        let message = self.message();
        let mut lines: Vec<String> = Vec::new();
        if let Some(content) = message["content"].as_str().filter(|c| !c.is_empty()) {
            lines.push(content.into());
        }
        for embed in message["embeds"].as_array().into_iter().flatten() {
            for key in ["title", "description"] {
                if let Some(text) = embed[key].as_str() {
                    lines.push(text.into());
                }
            }
            for field in embed["fields"].as_array().into_iter().flatten() {
                lines.push(format!(
                    "{}: {}",
                    field["name"].as_str().unwrap_or(""),
                    field["value"].as_str().unwrap_or("")
                ));
            }
            if let Some(footer) = embed["footer"]["text"].as_str() {
                lines.push(footer.into());
            }
        }
        lines.join("\n")
    }

    /// Whether only the person who asked sees it.
    pub fn private(&self) -> bool {
        self.message()["flags"].as_u64().is_some_and(|f| f & 64 != 0)
    }

    fn components(&self) -> Vec<&Value> {
        let rows = self.message()["components"].as_array().into_iter().flatten();
        rows.flat_map(|row| row["components"].as_array().into_iter().flatten()).collect()
    }

    /// The IDs of its buttons, or their links.
    pub fn buttons(&self) -> Vec<String> {
        let buttons = self.components().into_iter().filter(|c| c["type"] == 2);
        buttons.filter_map(|b| b["custom_id"].as_str().or(b["url"].as_str()).map(str::to_string)).collect()
    }

    /// The values of the choices in its menu.
    pub fn choices(&self) -> Vec<String> {
        let menus = self.components().into_iter().filter(|c| c["type"] == 3);
        let options = menus.flat_map(|m| m["options"].as_array().cloned().unwrap_or_default());
        options.filter_map(|o| o["value"].as_str().map(str::to_string)).collect()
    }

    /// Its suggestions, for answers to autocomplete, as values and names.
    pub fn suggestions(&self) -> Vec<(String, String)> {
        let choices = self.message()["choices"].as_array().cloned().unwrap_or_default();
        let pairs = choices.iter().map(|c| (c["value"].as_str(), c["name"].as_str()));
        pairs.filter_map(|(v, n)| Some((v?.to_string(), n?.to_string()))).collect()
    }
}

/// Discord, as far as a bot can tell: it sends the bot what people do, over the gateway, and
/// keeps what the bot sends back.
pub struct FakeDiscord<'a, T: crate::Handler + tinysdk::Sockets> {
    host: &'a TestHost<T>,
    sequence: Cell<u64>,
    guild: RefCell<Option<String>>,
}

impl<'a, T: crate::Handler + tinysdk::Sockets> FakeDiscord<'a, T> {
    /// A Discord that answers every request to its API, with `{}` unless a test says otherwise
    /// through the host, and makes new messages with the ID `1000`.
    pub fn new(host: &'a TestHost<T>) -> Self {
        host.on("*", &format!("{API}/*")).json(&json!({}));
        host.on("POST", &format!("{API}/channels/*")).json(&json!({ "id": "1000" }));
        host.on("POST", &format!("{API}/users/@me/channels")).json(&json!({ "id": "900" }));
        Self { host, sequence: Cell::new(0), guild: RefCell::new(Some("10".into())) }
    }

    /// Makes interactions come from the server with this ID, `10` until then, or from DMs.
    pub fn set_guild(&self, guild: Option<&str>) {
        self.guild.replace(guild.map(str::to_string));
    }

    /// The bot's gateway connection.
    pub fn socket(&self) -> Option<Socket> {
        self.host.connections().into_iter().rev().find(|c| c.open).map(|c| c.socket)
    }

    /// Says hello on the bot's connection, and that its session is ready, once it identified.
    pub async fn connect(&self) -> Result<()> {
        let socket = self.socket().ok_or_else(|| tinysdk::anyhow!("the bot didn't connect"))?;
        self.host.receive(socket, json!({ "op": 10, "d": { "heartbeat_interval": 41250 } }).to_string()).await?;
        let identified =
            self.host.connections().iter().any(|c| {
                c.socket == socket && c.sent.iter().any(|m| m.as_text().is_some_and(|t| t.contains("\"op\":2")))
            });
        tinysdk::ensure!(identified, "the bot didn't identify");
        let ready = json!({
            "session_id": "session",
            "resume_gateway_url": "wss://gateway-resume.discord.gg",
            "application": { "id": APPLICATION, "flags": 0 },
            "user": { "id": "99", "username": "tinybot", "discriminator": "0", "avatar": null },
            "guilds": [],
        });
        self.dispatch("READY", ready).await
    }

    /// Moves time on by `by`, as [`TestHost::advance`] does, acknowledging the bot's heartbeats
    /// on the way, so its connection stays up.
    pub async fn advance(&self, by: Duration) -> Result<()> {
        let mut left = by;
        while !left.is_zero() {
            let step = left.min(Duration::from_secs(30));
            self.host.advance(step).await;
            left -= step;
            if let Some(socket) = self.socket() {
                self.host.receive(socket, json!({ "op": 11 }).to_string()).await?;
            }
        }
        Ok(())
    }

    /// Sends the bot a dispatch, like `INTERACTION_CREATE`.
    pub async fn dispatch(&self, kind: &str, data: Value) -> Result<()> {
        let socket = self.socket().ok_or_else(|| tinysdk::anyhow!("the bot isn't connected"))?;
        let sequence = self.sequence.get() + 1;
        self.sequence.set(sequence);
        self.host.receive(socket, json!({ "op": 0, "s": sequence, "t": kind, "d": data }).to_string()).await
    }

    fn interaction(&self, person: &Person, kind: u8, data: Value) -> Value {
        let id = self.sequence.get() + 1;
        let guild = self.guild.borrow().clone();
        let owners = match &guild {
            Some(guild) => json!({ "0": guild }),
            None => json!({ "1": person.id }),
        };
        let mut interaction = json!({
            "id": id.to_string(),
            "application_id": APPLICATION,
            "type": kind,
            "token": format!("token-{id}"),
            "version": 1,
            "attachment_size_limit": 26_214_400,
            "authorizing_integration_owners": owners,
            "entitlements": [],
            "context": if guild.is_some() { 0 } else { 1 },
            "user": { "id": person.id, "username": person.name, "discriminator": "0", "avatar": null },
            "data": data,
        });
        if let Some(guild) = guild {
            interaction["guild_id"] = json!(guild);
        }
        interaction
    }

    /// `person` uses `/name` with `options`, given as names and values.
    pub async fn command(&self, person: &Person, name: &str, options: &[(&str, Value)]) -> Result<()> {
        let options: Vec<Value> =
            options.iter().map(|(n, v)| json!({ "name": n, "type": kind(v), "value": v })).collect();
        let data = json!({ "id": "1", "name": name, "type": 1, "options": options });
        self.dispatch("INTERACTION_CREATE", self.interaction(person, 2, data)).await
    }

    /// `person` types `typed` into `/name`'s option `option`, and gets the suggestions, as values
    /// and names. It fails when they don't come within three seconds, as Discord stops waiting
    /// then.
    pub async fn autocomplete(
        &self,
        person: &Person,
        name: &str,
        option: &str,
        typed: &str,
    ) -> Result<Vec<(String, String)>> {
        Ok(self.typing(person, name, option, &[typed]).await?.pop().unwrap_or_default())
    }

    /// `person` types into `/name`'s option `option` faster than the bot answers, which Discord
    /// asks for suggestions for each time, and gets each time's suggestions. They fail when any
    /// don't come within three seconds.
    pub async fn typing(
        &self,
        person: &Person,
        name: &str,
        option: &str,
        typed: &[&str],
    ) -> Result<Vec<Vec<(String, String)>>> {
        let mut asked = Vec::new();
        for typed in typed {
            let options = [json!({ "name": option, "type": 3, "value": typed, "focused": true })];
            let data = json!({ "id": "1", "name": name, "type": 1, "options": options });
            asked.push(format!("/interactions/{}/", self.sequence.get() + 1));
            self.dispatch("INTERACTION_CREATE", self.interaction(person, 4, data)).await?;
        }

        let started = self.host.now();
        loop {
            let answers: Vec<Option<Sent>> = asked
                .iter()
                .map(|path| self.replies().into_iter().find(|r| r.kind() == Some(8) && r.path.starts_with(path)))
                .collect();
            if answers.iter().all(Option::is_some) {
                return Ok(answers.into_iter().flatten().map(|a| a.suggestions()).collect());
            }
            if self.host.now().duration_since(started).unwrap_or_default() >= Duration::from_secs(3) {
                tinysdk::bail!("the bot didn't suggest anything within three seconds");
            }
            self.host.advance(Duration::from_millis(50)).await;
        }
    }

    /// `person` presses the button with this ID.
    pub async fn press(&self, person: &Person, id: &str) -> Result<()> {
        let data = json!({ "custom_id": id, "component_type": 2 });
        self.dispatch("INTERACTION_CREATE", self.interaction(person, 3, data)).await
    }

    /// `person` picks `value` in the newest menu the bot answered with.
    pub async fn pick(&self, person: &Person, value: &str) -> Result<()> {
        let menu = self.replies().into_iter().rev().find_map(|r| {
            let components = r.components().into_iter().find(|c| c["type"] == 3).cloned();
            components.and_then(|c| c["custom_id"].as_str().map(str::to_string))
        });
        let menu = menu.ok_or_else(|| tinysdk::anyhow!("the bot didn't answer with a menu"))?;
        let data = json!({ "custom_id": menu, "component_type": 3, "values": [value] });
        self.dispatch("INTERACTION_CREATE", self.interaction(person, 3, data)).await
    }

    /// Everything the bot sent Discord's API, oldest first.
    pub fn sent(&self) -> Vec<Sent> {
        let api = self.host.requests().into_iter().filter_map(|r| {
            let path = r.url.strip_prefix(API)?.to_string();
            Some(Sent { method: r.method.clone(), path, body: r.json().unwrap_or(Value::Null) })
        });
        api.collect()
    }

    /// What the bot answered interactions with, oldest first.
    pub fn replies(&self) -> Vec<Sent> {
        let replies = self.sent().into_iter();
        replies.filter(|s| s.path.starts_with("/interactions/") || s.path.starts_with("/webhooks/")).collect()
    }

    /// The newest answer to an interaction.
    ///
    /// # Panics
    ///
    /// When there isn't one.
    pub fn last_reply(&self) -> Sent {
        self.replies().pop().expect("the bot didn't answer anything")
    }

    /// The messages the bot posted in `channel`, or changed there, oldest first.
    pub fn posted(&self, channel: &str) -> Vec<Sent> {
        let prefix = format!("/channels/{channel}/messages");
        self.sent().into_iter().filter(|s| s.path.starts_with(&prefix)).collect()
    }

    /// The commands the bot last registered.
    pub fn registered(&self) -> Option<Value> {
        let commands = format!("/applications/{APPLICATION}/commands");
        self.sent().into_iter().rev().find(|s| s.method == "PUT" && s.path == commands).map(|s| s.body)
    }
}

fn kind(value: &Value) -> u8 {
    match value {
        Value::Bool(_) => 5,
        Value::Number(n) if n.is_f64() => 10,
        Value::Number(_) => 4,
        _ => 3,
    }
}
