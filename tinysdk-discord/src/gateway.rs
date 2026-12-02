// SPDX-License-Identifier: MPL-2.0

//! Discord's gateway without any IO: what to send, and when, from what arrives. [`Bot`] drives it
//! with tinystream's WebSockets and timers; tests drive it by hand.
//!
//! [`Bot`]: crate::Bot

use std::time::Duration;

use serde::Deserialize;
use serde_json::{Value, json};

/// Where a new session connects.
pub const URL: &str = "wss://gateway.discord.gg/?v=10&encoding=json";
const QUERY: &str = "?v=10&encoding=json";
const LONGEST_WAIT: Duration = Duration::from_secs(60);

/// What the gateway asks of whoever drives it.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Send this on the connection.
    Send(String),
    /// Call [`Gateway::heartbeat`] after `first`, then every `every`.
    Heartbeat { first: Duration, every: Duration },
    /// Something happened on Discord, like `INTERACTION_CREATE`.
    Dispatch { kind: String, data: Value },
    /// Close the connection with this code. [`Gateway::closed`] says what's next.
    Close(u16),
    /// Connect to `url`, after `after`.
    Connect { url: String, after: Duration },
    /// Stop: Discord won't take the bot back as it is.
    Stop(String),
}

struct Session {
    id: String,
    resume_url: String,
}

#[derive(Deserialize)]
struct Payload {
    op: u8,
    #[serde(default)]
    d: Value,
    s: Option<u64>,
    t: Option<String>,
}

/// One bot's connection to the gateway, across reconnects: it resumes the session it had when it
/// can, so nothing that happened in between is missed.
pub struct Gateway {
    token: String,
    intents: u64,
    session: Option<Session>,
    sequence: Option<u64>,
    acked: bool,
    jitter: f64,
    /// Connections in a row that ended before the session was ready, for how long to wait.
    failures: u32,
}

impl Gateway {
    pub fn new(token: impl Into<String>, intents: u64) -> Self {
        Self { token: token.into(), intents, session: None, sequence: None, acked: true, jitter: 1.0, failures: 0 }
    }

    /// The events it hears about, like `1` for servers. Commands and buttons arrive without any.
    pub fn set_intents(&mut self, intents: u64) {
        self.intents = intents;
    }

    /// Where to connect: back to the session's own address when there's one to resume.
    pub fn url(&self) -> String {
        match &self.session {
            Some(session) => format!("{}/{QUERY}", session.resume_url.trim_end_matches('/')),
            None => URL.into(),
        }
    }

    /// The connection opened. `jitter`, from 0 to 1, spreads the first heartbeat out, as Discord
    /// asks, so bots that connected together don't beat together.
    pub fn opened(&mut self, jitter: f64) {
        self.acked = true;
        self.jitter = jitter.clamp(0.0, 1.0);
    }

    /// Reads a message from the gateway.
    pub fn receive(&mut self, text: &str) -> Vec<Action> {
        let Ok(payload) = serde_json::from_str::<Payload>(text) else { return Vec::new() };
        if payload.s.is_some() {
            self.sequence = payload.s;
        }

        match payload.op {
            0 => {
                let kind = payload.t.unwrap_or_default();
                match kind.as_str() {
                    "READY" => {
                        let id = payload.d["session_id"].as_str().unwrap_or_default();
                        let url = payload.d["resume_gateway_url"].as_str().unwrap_or(URL);
                        self.session = Some(Session { id: id.into(), resume_url: url.into() });
                        self.failures = 0;
                    },
                    "RESUMED" => self.failures = 0,
                    _ => {},
                }
                vec![Action::Dispatch { kind, data: payload.d }]
            },
            1 => vec![Action::Send(self.beat())],
            // Reconnect, and resume.
            7 => vec![Action::Close(4000)],
            // The session is over unless `d` says it can be resumed.
            9 => {
                if payload.d.as_bool() != Some(true) {
                    self.forget();
                }
                vec![Action::Close(4000)]
            },
            10 => {
                let every = Duration::from_millis(payload.d["heartbeat_interval"].as_u64().unwrap_or(41_250));
                let first = every.mul_f64(self.jitter);
                vec![Action::Heartbeat { first, every }, Action::Send(self.hello())]
            },
            11 => {
                self.acked = true;
                Vec::new()
            },
            _ => Vec::new(),
        }
    }

    /// It's time to beat. A beat Discord didn't acknowledge means the connection is gone.
    pub fn heartbeat(&mut self) -> Vec<Action> {
        if !self.acked {
            return vec![Action::Close(4000)];
        }
        self.acked = false;
        vec![Action::Send(self.beat())]
    }

    /// The connection closed with `code`.
    pub fn closed(&mut self, code: u16) -> Action {
        match code {
            4004 => Action::Stop("Discord didn't take the bot's token".into()),
            4010..=4012 => {
                Action::Stop(format!("Discord closed the connection with {code}, which needs a new version"))
            },
            4013 | 4014 => Action::Stop("Discord didn't allow the intents the bot asked for".into()),
            // Sessions that can't be resumed.
            4007 | 4009 => {
                self.forget();
                self.again()
            },
            _ => self.again(),
        }
    }

    /// Connecting failed.
    pub fn failed(&mut self) -> Action {
        self.again()
    }

    fn again(&mut self) -> Action {
        let wait = Duration::from_secs(1u64 << self.failures.min(6)).min(LONGEST_WAIT);
        self.failures += 1;
        Action::Connect { url: self.url(), after: wait }
    }

    fn forget(&mut self) {
        self.session = None;
        self.sequence = None;
    }

    fn beat(&self) -> String {
        json!({ "op": 1, "d": self.sequence }).to_string()
    }

    /// Identifies a new session, or resumes the one there is.
    fn hello(&self) -> String {
        match &self.session {
            Some(session) => json!({
                "op": 6,
                "d": { "token": self.token, "session_id": session.id, "seq": self.sequence },
            }),
            None => json!({
                "op": 2,
                "d": {
                    "token": self.token,
                    "intents": self.intents,
                    "properties": { "os": "wasi", "browser": "tinystream", "device": "tinystream" },
                },
            }),
        }
        .to_string()
    }
}
