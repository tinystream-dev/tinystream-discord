// SPDX-License-Identifier: MPL-2.0

//! The bot: its connection to the gateway, kept up across drops, and what it does with the
//! interactions that arrive on it.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::task::Waker;
use std::time::UNIX_EPOCH;

use serde_json::{Value, json};
use tinysdk::websocket::{self, Message as WsMessage, Socket};
use tinysdk::{Extension, Result, error, info, spawn, store, timers, warn};
use twilight_model::application::interaction::{Interaction, InteractionData, InteractionType};

use crate::command::Command;
use crate::context::{Autocomplete, Context};
use crate::gateway::{Action, Gateway};
use crate::rest::Rest;

const HEARTBEAT: &str = "discord:heartbeat";
const CONNECT: &str = "discord:connect";

/// What a bot does besides its commands. Implement it for the extension's type.
#[allow(async_fn_in_trait)]
pub trait Handler: Extension {
    /// Someone pressed a button made with [`Button::new`](crate::Button::new), whose ID is `id`.
    /// Buttons keep working after the extension restarts, so their IDs carry what they're about,
    /// like `approve:12`.
    ///
    /// Without an answer, the press is acknowledged and nothing changes.
    async fn button(&self, ctx: &Context<Self>, id: &str) -> Result<()> {
        let _ = (ctx, id);
        Ok(())
    }
}

/// A choice someone will pick, and whoever waits for it.
#[derive(Default)]
pub(crate) struct Slot {
    pub interaction: RefCell<Option<Interaction>>,
    pub waker: RefCell<Option<Waker>>,
}

pub(crate) struct Shared {
    pub rest: Rest,
    gateway: RefCell<Gateway>,
    socket: Cell<Option<Socket>>,
    application: RefCell<Option<String>>,
    pub picks: RefCell<HashMap<String, Rc<Slot>>>,
    nonce: Cell<u64>,
}

impl Shared {
    pub fn next_nonce(&self) -> u64 {
        let nonce = self.nonce.get() + 1;
        self.nonce.set(nonce);
        nonce
    }
}

/// A Discord bot, kept in the extension: it connects to Discord's gateway when it starts, keeps
/// the connection up, and runs its commands.
///
/// The extension hands it what tinystream tells it about the connection and its timers:
///
/// ```ignore
/// #[export]
/// impl Sockets for Discord {
///     async fn received(&self, socket: Socket, message: Message) -> Result<()> {
///         self.bot.received(socket, message).await
///     }
///
///     async fn closed(&self, socket: Socket, code: u16, reason: &str) -> Result<()> {
///         self.bot.closed(socket, code, reason).await
///     }
/// }
///
/// #[export]
/// impl Timers for Discord {
///     async fn fired(&self, name: &str) -> Result<()> {
///         self.bot.fired(name).await
///     }
/// }
/// ```
///
/// It needs `discord.com` under `http`, `gateway.discord.gg` and `*.discord.gg` under
/// `websocket`, and `store = true` in the extension's `Cargo.toml`.
pub struct Bot<T> {
    shared: Rc<Shared>,
    commands: Vec<Command<T>>,
}

impl<T: Handler> Bot<T> {
    /// A bot with the token from the Bot page of its app in Discord's developer portal.
    pub fn new(token: impl Into<String>) -> Self {
        let token = token.into();
        let shared = Shared {
            rest: Rest::new(token.clone()),
            gateway: RefCell::new(Gateway::new(token, 0)),
            socket: Cell::new(None),
            application: RefCell::new(None),
            picks: RefCell::new(HashMap::new()),
            nonce: Cell::new(0),
        };
        Self { shared: Rc::new(shared), commands: Vec::new() }
    }

    /// The events it hears about on the gateway, like `1` for servers. Commands and buttons
    /// arrive without any.
    pub fn intents(self, intents: u64) -> Self {
        self.shared.gateway.borrow_mut().set_intents(intents);
        self
    }

    pub fn command(mut self, command: Command<T>) -> Self {
        self.commands.push(command);
        self
    }

    pub fn commands(mut self, commands: impl IntoIterator<Item = Command<T>>) -> Self {
        self.commands.extend(commands);
        self
    }

    /// Connects to Discord, without waiting for it. Call it from `Extension::start`.
    pub fn start(&self) {
        let shared = self.shared.clone();
        spawn(async move { connect(&shared).await });
    }

    /// Discord's API, as the bot.
    pub fn rest(&self) -> &Rest {
        &self.shared.rest
    }

    /// The bot's application ID, once it connected.
    pub fn application_id(&self) -> Option<String> {
        self.shared.application.borrow().clone()
    }

    /// Hands it a message from tinystream's `Sockets::received`.
    pub async fn received(&self, socket: Socket, message: WsMessage) -> Result<()> {
        if self.shared.socket.get() != Some(socket) {
            return Ok(());
        }
        let Some(text) = message.as_text() else { return Ok(()) };
        let actions = self.shared.gateway.borrow_mut().receive(text);
        for action in actions {
            self.perform(socket, action).await;
        }
        Ok(())
    }

    /// Hands it a connection closing, from tinystream's `Sockets::closed`.
    pub async fn closed(&self, socket: Socket, code: u16, reason: &str) -> Result<()> {
        if self.shared.socket.get() != Some(socket) {
            return Ok(());
        }
        self.shared.socket.set(None);
        timers::cancel(HEARTBEAT);
        match self.shared.gateway.borrow_mut().closed(code) {
            Action::Connect { after, .. } => {
                info!("Discord closed the connection ({code} {reason}); connecting again");
                timers::after(CONNECT, after);
            },
            Action::Stop(reason) => error!("{reason}"),
            _ => {},
        }
        Ok(())
    }

    /// Hands it a timer going off, from tinystream's `Timers::fired`. It only looks at its own,
    /// whose names start with `discord:`.
    pub async fn fired(&self, name: &str) -> Result<()> {
        match name {
            HEARTBEAT => {
                let Some(socket) = self.shared.socket.get() else { return Ok(()) };
                let actions = self.shared.gateway.borrow_mut().heartbeat();
                for action in actions {
                    self.perform(socket, action).await;
                }
            },
            CONNECT => connect(&self.shared).await,
            _ => {},
        }
        Ok(())
    }

    async fn perform(&self, socket: Socket, action: Action) {
        match action {
            Action::Send(text) => {
                if let Err(e) = socket.send(text).await {
                    warn!("couldn't send to Discord: {e:#}");
                }
            },
            Action::Heartbeat { first, every } => timers::set(HEARTBEAT, first, Some(every)),
            Action::Dispatch { kind, data } => self.dispatch(&kind, data),
            Action::Close(code) => {
                let _ = socket.close(code, "reconnecting").await;
            },
            Action::Connect { after, .. } => timers::after(CONNECT, after),
            Action::Stop(reason) => error!("{reason}"),
        }
    }

    fn dispatch(&self, kind: &str, data: Value) {
        match kind {
            "READY" => {
                let app = data["application"]["id"].as_str().unwrap_or_default().to_string();
                let name = data["user"]["username"].as_str().unwrap_or("the bot");
                info!("connected to Discord as {name}");
                self.shared.application.replace(Some(app.clone()));
                let commands = Value::Array(self.commands.iter().map(Command::to_json).collect());
                let shared = self.shared.clone();
                spawn(async move { register(&shared, &app, commands).await });
            },
            "INTERACTION_CREATE" => match serde_json::from_value::<Interaction>(data) {
                Ok(interaction) => self.interaction(interaction),
                Err(e) => warn!("couldn't read an interaction from Discord: {e}"),
            },
            _ => {},
        }
    }

    fn interaction(&self, interaction: Interaction) {
        let Some(data) = T::running() else { return };
        let shared = self.shared.clone();

        match (interaction.kind, &interaction.data) {
            (InteractionType::ApplicationCommand, Some(InteractionData::ApplicationCommand(command))) => {
                let Some(run) = self.commands.iter().find(|c| c.name == command.name).map(|c| c.run) else {
                    warn!("Discord sent /{}, which the bot doesn't have", command.name);
                    return;
                };
                let ctx = Rc::new(Context::new(data, shared, interaction, false));
                spawn(async move {
                    if let Err(e) = run(ctx.clone()).await {
                        ctx.failed(&e).await;
                    }
                });
            },
            (InteractionType::ApplicationCommandAutocomplete, Some(InteractionData::ApplicationCommand(command))) => {
                let Some(complete) = self.commands.iter().find(|c| c.name == command.name).and_then(|c| c.autocomplete)
                else {
                    return;
                };
                let (id, token, name) = (interaction.id.to_string(), interaction.token.clone(), command.name.clone());
                let asked = created(interaction.id.get());
                let got = millis();
                let ac = Autocomplete::new(data, interaction);
                spawn(async move {
                    let choices = complete(ac).await.unwrap_or_else(|e| {
                        warn!("suggestions for /{name} failed: {e:#}");
                        Vec::new()
                    });
                    let found = millis();
                    let choices: Vec<Value> = choices.iter().take(25).map(|c| c.to_json()).collect();
                    let body = json!({ "type": 8, "data": { "choices": choices } });
                    if let Err(e) = shared.rest.post(&format!("/interactions/{id}/{token}/callback"), &body).await {
                        // Discord waits three seconds for them; this says where they went.
                        warn!(
                            "couldn't send suggestions for /{name}: {e:#} (they reached the bot {}ms after they were \
                             asked for, took {}ms to find, and {}ms to send)",
                            got.saturating_sub(asked),
                            found - got,
                            millis() - found,
                        );
                    }
                });
            },
            (InteractionType::MessageComponent, Some(InteractionData::MessageComponent(component))) => {
                let id = component.custom_id.clone();
                if id.starts_with("pick:") {
                    let slot = shared.picks.borrow().get(&id).cloned();
                    match slot {
                        Some(slot) => {
                            slot.interaction.replace(Some(interaction));
                            if let Some(waker) = slot.waker.borrow_mut().take() {
                                waker.wake();
                            }
                        },
                        None => {
                            let ctx = Context::new(data, shared, interaction, true);
                            spawn(async move {
                                let _ = ctx.update("That menu isn't waiting anymore; try again.").await;
                            });
                        },
                    }
                    return;
                }

                let ctx = Rc::new(Context::new(data, shared, interaction, true));
                spawn(async move {
                    if let Err(e) = ctx.data().button(&ctx, &id).await {
                        ctx.failed(&e).await;
                    }
                    if !ctx.has_answered() {
                        let _ = ctx.defer_private().await;
                    }
                });
            },
            _ => {},
        }
    }
}

/// The Unix time in milliseconds when something with this Discord ID was made.
fn created(id: u64) -> u64 {
    (id >> 22) + 1_420_070_400_000
}

fn millis() -> u64 {
    timers::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

async fn connect(shared: &Rc<Shared>) {
    if shared.socket.get().is_some() {
        return;
    }
    let url = shared.gateway.borrow().url();
    match websocket::connect(url.as_str()).await {
        Ok(socket) => {
            let now = timers::now().duration_since(UNIX_EPOCH).unwrap_or_default();
            shared.gateway.borrow_mut().opened(f64::from(now.subsec_nanos()) / 1e9);
            shared.socket.set(Some(socket));
        },
        Err(e) => {
            warn!("couldn't connect to Discord: {e:#}");
            if let Action::Connect { after, .. } = shared.gateway.borrow_mut().failed() {
                timers::after(CONNECT, after);
            }
        },
    }
}

/// Registers the commands with Discord, unless they're as they were registered last.
async fn register(shared: &Shared, app: &str, commands: Value) {
    let key = format!("discord:commands:{app}");
    let written = commands.to_string();
    if store::get::<String>(&key).await.ok().flatten().as_deref() == Some(written.as_str()) {
        return;
    }
    match shared.rest.put(&format!("/applications/{app}/commands"), &commands).await {
        Ok(_) => {
            let _ = store::set(&key, &written).await;
            info!("registered {} commands with Discord", commands.as_array().map_or(0, Vec::len));
        },
        Err(e) => error!("couldn't register the commands with Discord: {e:#}"),
    }
}
