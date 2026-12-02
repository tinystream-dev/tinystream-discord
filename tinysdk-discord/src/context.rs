// SPDX-License-Identifier: MPL-2.0

//! What a command or a button gets: who's asking, and ways to answer them.

use std::cell::{Cell, Ref, RefCell};
use std::fmt;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context as Cx, Poll};
use std::time::Duration;

use serde_json::{Value, json};
use tinysdk::{HostError, Result, User, accounts, timers};
use twilight_model::application::interaction::application_command::CommandOptionValue;
use twilight_model::application::interaction::{Interaction, InteractionData};

use crate::bot::{Shared, Slot};
use crate::command::{Arg, Choice};
use crate::message::Message;
use crate::rest::Rest;

/// How long someone has to make a choice in [`Context::pick`].
const PICK_TIME: Duration = Duration::from_secs(5 * 60);

/// An error saying the person was already told what went wrong, like by
/// [`Context::linked_user`]. Commands return it with `?`, and nothing more is said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Replied;

impl fmt::Display for Replied {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("they were told already")
    }
}

impl std::error::Error for Replied {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answered {
    No,
    Deferred,
    Yes,
}

/// Where the interaction being answered came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Command,
    Button,
    /// A choice in [`Context::pick`], whose message answers replace.
    Pick,
}

/// A slash command, or a button press, and the means to answer it.
///
/// Discord waits three seconds for an answer. Commands that take longer
/// [`defer`](Context::defer) first, and answer when they're ready.
pub struct Context<T> {
    data: Rc<T>,
    shared: Rc<Shared>,
    interaction: RefCell<Interaction>,
    answered: Cell<Answered>,
    source: Cell<Source>,
    private: Cell<bool>,
}

impl<T> Context<T> {
    pub(crate) fn new(data: Rc<T>, shared: Rc<Shared>, interaction: Interaction, button: bool) -> Self {
        Self {
            data,
            shared,
            interaction: RefCell::new(interaction),
            answered: Cell::new(Answered::No),
            source: Cell::new(if button { Source::Button } else { Source::Command }),
            private: Cell::new(false),
        }
    }

    /// The extension, as it's running.
    pub fn data(&self) -> &T {
        &self.data
    }

    /// The interaction as Discord sent it, for anything the context doesn't say.
    pub fn interaction(&self) -> Ref<'_, Interaction> {
        self.interaction.borrow()
    }

    /// Discord's API, as the bot.
    pub fn rest(&self) -> &Rest {
        &self.shared.rest
    }

    /// The Discord account of the person who used the command or pressed the button.
    pub fn author_id(&self) -> String {
        self.interaction.borrow().author_id().map(|id| id.to_string()).unwrap_or_default()
    }

    /// What Discord shows for them: their display name, or their username.
    pub fn author_name(&self) -> String {
        let interaction = self.interaction.borrow();
        let author = interaction.author();
        author.map(|a| a.global_name.clone().unwrap_or_else(|| a.name.clone())).unwrap_or_default()
    }

    /// Their username, which is unique on Discord.
    pub fn author_username(&self) -> String {
        self.interaction.borrow().author().map(|a| a.name.clone()).unwrap_or_default()
    }

    /// The server it happened in, unless it was in DMs or outside servers the bot is in.
    pub fn guild_id(&self) -> Option<String> {
        self.interaction.borrow().guild_id.map(|id| id.to_string())
    }

    /// The ID of the button pressed, or of the choice picked.
    pub fn custom_id(&self) -> Option<String> {
        match &self.interaction.borrow().data {
            Some(InteractionData::MessageComponent(data)) => Some(data.custom_id.clone()),
            _ => None,
        }
    }

    #[doc(hidden)]
    pub fn option<A: Arg>(&self, name: &str) -> Result<A> {
        let interaction = self.interaction.borrow();
        let value = option(&interaction, name);
        A::from_value(value).map_err(|e| tinysdk::anyhow!("{name} {e}"))
    }

    /// Answers where everyone in the channel sees it.
    pub async fn reply(&self, message: impl Into<Message>) -> Result<()> {
        self.answer(message.into(), false).await
    }

    /// Answers so only the person who asked sees it.
    pub async fn reply_private(&self, message: impl Into<Message>) -> Result<()> {
        self.answer(message.into(), true).await
    }

    /// Changes the message whose button was pressed, rather than answering with a new one.
    pub async fn update(&self, message: impl Into<Message>) -> Result<()> {
        let message = message.into();
        if self.answered.get() == Answered::No {
            self.callback(json!({ "type": 7, "data": message.to_json(false) })).await?;
            self.answered.set(Answered::Yes);
            Ok(())
        } else {
            self.edit_original(&message).await
        }
    }

    /// Says an answer is coming, so Discord waits up to 15 minutes for it instead of three
    /// seconds. Only the person who asked will see it.
    pub async fn defer_private(&self) -> Result<()> {
        self.defer_as(true).await
    }

    /// Says an answer is coming, which everyone in the channel will see.
    pub async fn defer(&self) -> Result<()> {
        self.defer_as(false).await
    }

    async fn defer_as(&self, private: bool) -> Result<()> {
        if self.answered.get() != Answered::No {
            return Ok(());
        }
        let body = match self.source.get() {
            Source::Command => json!({ "type": 5, "data": { "flags": if private { 64 } else { 0 } } }),
            // Updates the message the button is on, when the answer comes.
            Source::Button | Source::Pick => json!({ "type": 6 }),
        };
        self.callback(body).await?;
        self.private.set(private);
        self.answered.set(Answered::Deferred);
        Ok(())
    }

    /// Asks the person to pick one of `choices`, up to 25, from a menu under `prompt` that only
    /// they see, and gives what they picked: a choice's value. `None` when they didn't pick
    /// within five minutes, which they're told.
    ///
    /// Answers after a pick replace the menu.
    pub async fn pick<C: Into<Choice>>(
        &self,
        prompt: impl Into<Message>,
        choices: impl IntoIterator<Item = C>,
    ) -> Result<Option<String>> {
        let id = format!("pick:{}", self.shared.next_nonce());
        let options: Vec<Value> = choices
            .into_iter()
            .take(25)
            .map(|c| {
                let c = c.into();
                json!({ "label": crate::message::cut(c.name, 100), "value": c.value })
            })
            .collect();
        let mut message = prompt.into();
        message.select = Some(json!({ "type": 3, "custom_id": id, "options": options }));

        let slot = Rc::new(Slot::default());
        self.shared.picks.borrow_mut().insert(id.clone(), slot.clone());
        if let Err(e) = self.answer(message, true).await {
            self.shared.picks.borrow_mut().remove(&id);
            return Err(e);
        }

        let picked = race(Picked(slot.clone()), timers::sleep(PICK_TIME)).await;
        self.shared.picks.borrow_mut().remove(&id);
        match picked {
            Some(interaction) => {
                let value = match &interaction.data {
                    Some(InteractionData::MessageComponent(data)) => data.values.first().cloned(),
                    _ => None,
                };
                self.interaction.replace(interaction);
                self.answered.set(Answered::No);
                self.source.set(Source::Pick);
                Ok(value)
            },
            None => {
                self.edit_original(&Message::text("That took too long; try again.")).await?;
                Ok(None)
            },
        }
    }

    /// The tinystream account linked to the person's Discord account. When there isn't one, they're
    /// told to link it with `/link`, and it's [`Replied`], for `?`.
    pub async fn linked_user(&self) -> Result<User> {
        match accounts::user_of(&self.author_id()).await? {
            Some(user) => Ok(user),
            None => {
                self.reply_private("Link your account first, with `/link`.").await?;
                Err(Replied.into())
            },
        }
    }

    async fn answer(&self, message: Message, private: bool) -> Result<()> {
        match self.answered.get() {
            Answered::No => {
                // Answers to a pick replace its menu; other answers are new messages.
                let kind = if self.source.get() == Source::Pick { 7 } else { 4 };
                self.callback(json!({ "type": kind, "data": message.to_json(private) })).await?;
                self.private.set(private);
                self.answered.set(Answered::Yes);
            },
            // A deferred button press keeps its message, which only `update` changes.
            Answered::Deferred if self.source.get() == Source::Button => {
                let (app, token) = self.webhook();
                self.shared.rest.post(&format!("/webhooks/{app}/{token}"), &message.to_json(private)).await?;
                self.answered.set(Answered::Yes);
            },
            Answered::Deferred => {
                self.edit_original(&message).await?;
                self.answered.set(Answered::Yes);
            },
            Answered::Yes => {
                let (app, token) = self.webhook();
                self.shared.rest.post(&format!("/webhooks/{app}/{token}"), &message.to_json(private)).await?;
            },
        }
        Ok(())
    }

    async fn edit_original(&self, message: &Message) -> Result<()> {
        let (app, token) = self.webhook();
        let body = message.to_json(self.private.get());
        self.shared.rest.patch(&format!("/webhooks/{app}/{token}/messages/@original"), &body).await?;
        Ok(())
    }

    async fn callback(&self, body: Value) -> Result<()> {
        let (id, token) = {
            let interaction = self.interaction.borrow();
            (interaction.id.to_string(), interaction.token.clone())
        };
        self.shared.rest.post(&format!("/interactions/{id}/{token}/callback"), &body).await?;
        Ok(())
    }

    fn webhook(&self) -> (String, String) {
        let interaction = self.interaction.borrow();
        (interaction.application_id.to_string(), interaction.token.clone())
    }

    /// Whether anything answered yet.
    pub(crate) fn has_answered(&self) -> bool {
        self.answered.get() != Answered::No
    }

    /// Tells the person what went wrong, unless they were told already.
    pub(crate) async fn failed(&self, error: &tinysdk::Error) {
        if error.is::<Replied>() {
            return;
        }
        tinysdk::warn!("/{} failed: {error:#}", self.command_name());
        let text = match error.downcast_ref::<HostError>() {
            Some(HostError::Denied(m) | HostError::Refused(m) | HostError::NotFound(m)) => sentence(m),
            _ => "Something went wrong. It's in the extension's log on tinystream.".to_string(),
        };
        let _ = self.reply_private(text).await;
    }

    fn command_name(&self) -> String {
        match &self.interaction.borrow().data {
            Some(InteractionData::ApplicationCommand(data)) => data.name.clone(),
            Some(InteractionData::MessageComponent(data)) => data.custom_id.clone(),
            _ => String::new(),
        }
    }
}

/// What an autocomplete function gets: what's typed so far, and the other options filled in.
pub struct Autocomplete<T> {
    data: Rc<T>,
    interaction: Interaction,
}

impl<T> Autocomplete<T> {
    pub(crate) fn new(data: Rc<T>, interaction: Interaction) -> Self {
        Self { data, interaction }
    }

    pub fn data(&self) -> &T {
        &self.data
    }

    pub fn interaction(&self) -> &Interaction {
        &self.interaction
    }

    /// The Discord account of the person typing.
    pub fn author_id(&self) -> String {
        self.interaction.author_id().map(|id| id.to_string()).unwrap_or_default()
    }

    /// The name of the option being typed in, and what's typed so far.
    #[doc(hidden)]
    pub fn focused(&self) -> (String, String) {
        let Some(InteractionData::ApplicationCommand(data)) = &self.interaction.data else { return Default::default() };
        data.options
            .iter()
            .find_map(|o| match &o.value {
                CommandOptionValue::Focused(text, _) => Some((o.name.clone(), text.clone())),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Another option, as it's filled in so far.
    pub fn option<A: Arg>(&self, name: &str) -> Result<A> {
        A::from_value(option(&self.interaction, name)).map_err(|e| tinysdk::anyhow!("{name} {e}"))
    }
}

fn option<'a>(interaction: &'a Interaction, name: &str) -> Option<&'a CommandOptionValue> {
    match &interaction.data {
        Some(InteractionData::ApplicationCommand(data)) => {
            data.options.iter().find(|o| o.name == name).map(|o| &o.value)
        },
        _ => None,
    }
}

/// `message` as a sentence: tinystream's errors start lowercase and end without a full stop.
fn sentence(message: &str) -> String {
    let mut chars = message.trim().chars();
    let mut out: String = chars.next().map(|c| c.to_uppercase().collect()).unwrap_or_default();
    out.extend(chars);
    if !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

/// Waits for a choice to be picked.
struct Picked(Rc<Slot>);

impl Future for Picked {
    type Output = Interaction;

    fn poll(self: Pin<&mut Self>, cx: &mut Cx<'_>) -> Poll<Interaction> {
        match self.0.interaction.borrow_mut().take() {
            Some(interaction) => Poll::Ready(interaction),
            None => {
                *self.0.waker.borrow_mut() = Some(cx.waker().clone());
                Poll::Pending
            },
        }
    }
}

/// What `first` gives, unless `second` is done first.
async fn race<A: Future, B: Future>(first: A, second: B) -> Option<A::Output> {
    let mut first = std::pin::pin!(first);
    let mut second = std::pin::pin!(second);
    std::future::poll_fn(|cx| {
        if let Poll::Ready(value) = first.as_mut().poll(cx) {
            return Poll::Ready(Some(value));
        }
        if second.as_mut().poll(cx).is_ready() {
            return Poll::Ready(None);
        }
        Poll::Pending
    })
    .await
}
