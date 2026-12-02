// SPDX-License-Identifier: MPL-2.0

//! Discord's HTTP API, through tinystream: `discord.com` has to be under `http` in the
//! extension's `Cargo.toml`.

use std::fmt;
use std::rc::Rc;
use std::time::Duration;

use serde_json::{Value, json};
use tinysdk::{Result, http, timers};

use crate::message::Message;

pub const API: &str = "https://discord.com/api/v10";
const AGENT: &str =
    concat!("DiscordBot (https://github.com/tinystream-dev/tinystream-discord, ", env!("CARGO_PKG_VERSION"), ")");

/// An answer from Discord that isn't a success, with what Discord said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscordError {
    pub status: u16,
    /// Discord's own code, like 50001 for a channel the bot can't see.
    pub code: Option<u64>,
    pub message: String,
}

impl fmt::Display for DiscordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(code) => write!(f, "Discord answered {}: {} ({code})", self.status, self.message),
            None => write!(f, "Discord answered {}: {}", self.status, self.message),
        }
    }
}

impl std::error::Error for DiscordError {}

/// Calls Discord's API as the bot.
#[derive(Clone)]
pub struct Rest {
    token: Rc<str>,
}

impl Rest {
    pub fn new(token: impl Into<String>) -> Self {
        Self { token: token.into().into() }
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, None).await
    }

    pub async fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.send("POST", path, Some(body)).await
    }

    pub async fn patch(&self, path: &str, body: &Value) -> Result<Value> {
        self.send("PATCH", path, Some(body)).await
    }

    pub async fn put(&self, path: &str, body: &Value) -> Result<Value> {
        self.send("PUT", path, Some(body)).await
    }

    /// Calls `path`, under [`API`]. When Discord says to slow down, it waits as long as it's told
    /// and tries again, twice at most.
    pub async fn send(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        let mut attempt = 0;
        loop {
            let mut request = http::request(method, format!("{API}{path}"))
                .header("Authorization", format!("Bot {}", self.token))
                .header("User-Agent", AGENT);
            if let Some(body) = body {
                request = request.json(body);
            }
            let response = request.send().await?;
            let answer: Value = serde_json::from_slice(&response.body).unwrap_or(Value::Null);

            if response.status == 429 && attempt < 2 {
                let wait = answer["retry_after"].as_f64().unwrap_or(1.0).clamp(0.0, 60.0);
                timers::sleep(Duration::from_secs_f64(wait)).await;
                attempt += 1;
                continue;
            }
            if !response.is_success() {
                let message = answer["message"].as_str().map(str::to_string);
                let message =
                    message.unwrap_or_else(|| String::from_utf8_lossy(&response.body).chars().take(200).collect());
                return Err(DiscordError { status: response.status, code: answer["code"].as_u64(), message }.into());
            }
            return Ok(answer);
        }
    }

    /// The servers the bot is in, as IDs and names.
    pub async fn guilds(&self) -> Result<Vec<(String, String)>> {
        let guilds = self.get("/users/@me/guilds").await?;
        let guilds = guilds.as_array().into_iter().flatten();
        Ok(guilds.filter_map(|g| Some((g["id"].as_str()?.to_string(), g["name"].as_str()?.to_string()))).collect())
    }

    /// The channels in `guild` that messages can be posted in, as IDs and names like `#news`, in
    /// the order Discord shows them.
    pub async fn text_channels(&self, guild: &str) -> Result<Vec<(String, String)>> {
        let channels = self.get(&format!("/guilds/{guild}/channels")).await?;
        let mut channels: Vec<(i64, String, String)> = channels
            .as_array()
            .into_iter()
            .flatten()
            // Text and announcement channels.
            .filter(|c| matches!(c["type"].as_u64(), Some(0 | 5)))
            .filter_map(|c| {
                let position = c["position"].as_i64().unwrap_or(0);
                Some((position, c["id"].as_str()?.to_string(), format!("#{}", c["name"].as_str()?)))
            })
            .collect();
        channels.sort();
        Ok(channels.into_iter().map(|(_, id, name)| (id, name)).collect())
    }

    /// Posts `message` in `channel`, and gives the message's ID.
    pub async fn send_message(&self, channel: &str, message: &Message) -> Result<String> {
        let sent = self.post(&format!("/channels/{channel}/messages"), &message.to_json(false)).await?;
        Ok(sent["id"].as_str().unwrap_or_default().to_string())
    }

    pub async fn edit_message(&self, channel: &str, id: &str, message: &Message) -> Result<()> {
        self.patch(&format!("/channels/{channel}/messages/{id}"), &message.to_json(false)).await?;
        Ok(())
    }

    /// Sends `message` to `user` directly. It only arrives when they share a server with the bot,
    /// or added it to their account.
    pub async fn send_direct(&self, user: &str, message: &Message) -> Result<String> {
        let channel = self.post("/users/@me/channels", &json!({ "recipient_id": user })).await?;
        let channel = channel["id"].as_str().unwrap_or_default().to_string();
        self.send_message(&channel, message).await
    }
}
