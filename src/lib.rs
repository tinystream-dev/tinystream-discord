// SPDX-License-Identifier: AGPL-3.0-or-later

//! tinystream's official Discord bot: requests, invites and announcements, from a bot each admin
//! makes for their own server.

mod announce;
mod approvals;
mod commands;

use std::cell::RefCell;
use std::collections::HashMap;

use tinysdk::metadata::Title;
use tinysdk::prelude::*;
use tinysdk::websocket::{Message as WsMessage, Socket};
// Rather than the one in tinysdk's prelude, for errors.
use tinysdk_discord::Context;
use tinysdk_discord::prelude::*;
use tinysdk_discord::rest::DiscordError;

#[derive(Settings)]
struct Config {
    /// Your bot's token, from the Bot page of your app in Discord's developer portal.
    token: Secret<String>,
    /// The Discord server announcements and approvals go to. Once the token is saved, this lists
    /// the servers the bot is in.
    #[setting(options = guilds, label = "Server")]
    guild: Option<String>,
    /// Where each library's new episodes and movies are announced. Libraries without a channel
    /// stay quiet. Once a server is saved, this lists its channels.
    #[setting(options = channels, label = "Announcements")]
    channels: Map<Library, String>,
    /// Where requests that need a yes go, with Approve and Decline buttons for anyone who can
    /// manage requests, and where decisions are announced.
    #[setting(options = channels, label = "Approvals")]
    approvals: Option<String>,
}

async fn guilds() -> Result<Vec<(String, String)>> {
    match Discord::running() {
        Some(discord) => discord.bot.rest().guilds().await,
        None => Ok(Vec::new()),
    }
}

async fn channels() -> Result<Vec<(String, String)>> {
    let Some(discord) = Discord::running() else { return Ok(Vec::new()) };
    let Some(guild) = discord.config.guild.clone() else { return Ok(Vec::new()) };
    discord.bot.rest().text_channels(&guild).await
}

struct Discord {
    config: Config,
    bot: Bot<Discord>,
    /// Titles suggested to `/request`, by the value it gets back.
    suggested: RefCell<HashMap<String, Title>>,
    /// What searches for suggestions found, by what was typed.
    searched: RefCell<HashMap<String, Vec<Title>>>,
    /// How many times each Discord account asked for suggestions, to look up only the last.
    typing: RefCell<HashMap<String, u64>>,
}

#[export]
impl Extension for Discord {
    type Settings = Config;

    async fn start(config: Config) -> Result<Self> {
        let bot = Bot::new(config.token.reveal().clone()).commands([
            commands::link(),
            commands::unlink(),
            commands::request(),
            commands::invite(),
        ]);
        bot.start();
        let (suggested, searched, typing) = Default::default();
        Ok(Self { config, bot, suggested, searched, typing })
    }
}

#[export]
impl Sockets for Discord {
    async fn received(&self, socket: Socket, message: WsMessage) -> Result<()> {
        self.bot.received(socket, message).await
    }

    async fn closed(&self, socket: Socket, code: u16, reason: &str) -> Result<()> {
        self.bot.closed(socket, code, reason).await
    }
}

#[export]
impl Timers for Discord {
    async fn fired(&self, name: &str) -> Result<()> {
        self.bot.fired(name).await
    }
}

impl Handler for Discord {
    async fn button(&self, ctx: &Context<Self>, id: &str) -> Result<()> {
        approvals::pressed(self, ctx, id).await
    }
}

#[export]
impl Events for Discord {
    /// A season comes in as one message, once nothing more came for five minutes.
    #[batch(by = show, quiet = "5m", at_most = "30m")]
    async fn imported(&self, imports: Vec<Imported>) -> Result<()> {
        announce::imported(self, imports).await
    }

    async fn request_created(&self, request: Request) -> Result<()> {
        approvals::created(self, request).await
    }

    async fn request_approved(&self, request: Request) -> Result<()> {
        approvals::decided(self, request, true).await
    }

    async fn request_declined(&self, request: Request) -> Result<()> {
        approvals::decided(self, request, false).await
    }
}

#[export]
impl Notifier for Discord {
    type Recipient = ();

    async fn send(&self, _: (), notification: Notification) -> Result<()> {
        let Some(identity) = accounts::identity_of(notification.user).await? else {
            info!("didn't send a notification to {}, who hasn't linked a Discord account", notification.user.id());
            return Ok(());
        };

        let mut embed = Embed::new().title(&notification.title);
        if let Some(body) = &notification.body {
            embed = embed.description(body);
        }
        if let Some(image) = notification.image.as_ref().filter(|i| i.starts_with("http")) {
            embed = embed.thumbnail(image);
        }
        if let Some(link) = notification.link.as_ref().filter(|l| l.starts_with("http")) {
            embed = embed.url(link);
        }

        match self.bot.rest().send_direct(&identity.id, &embed.into()).await {
            Ok(_) => Ok(()),
            // They don't share a server with the bot, or don't take messages from it: trying
            // again won't change that.
            Err(e) if e.downcast_ref::<DiscordError>().is_some_and(|d| d.code == Some(50007)) => {
                warn!("Discord won't let the bot message {}: {e}", identity.name);
                Ok(())
            },
            Err(e) => Err(e),
        }
    }
}

#[derive(Action)]
enum Act {
    Unlink,
}

#[export]
impl UserSettings for Discord {
    type Action = Act;

    async fn view(&self, user: User) -> Result<View<Act>> {
        let section = view::section("Discord");
        let section = match accounts::identity_of(user).await? {
            Some(identity) => section.child(
                view::row("Linked to").detail(identity.name).child(view::button("Unlink", Act::Unlink).danger()),
            ),
            None => section.description("Request shows and make invites from Discord.").child(view::text(
                "Use /link in Discord, in the server with the bot or in a DM with it, then open the link it gives you \
                 while you're signed in here.",
            )),
        };
        Ok(section.into())
    }

    async fn act(&self, user: User, action: Act, _: Values) -> Result<Reply<Act>> {
        match action {
            Act::Unlink => {
                accounts::unlink(user).await?;
                Ok(Reply::refresh())
            },
        }
    }
}

#[cfg(test)]
mod tests;
