// SPDX-License-Identifier: AGPL-3.0-or-later

//! Requests in the approvals channel: posted with Approve and Decline buttons while they wait,
//! and changed to say what was decided.

use serde::{Deserialize, Serialize};
use tinysdk::events::Request;
use tinysdk::users::{self, RequestState};
use tinysdk::{HostError, Result, store};
use tinysdk_discord::{Button, Context, Embed, Message};

use crate::Discord;

const WAITING: u32 = 0xF0B232;
const APPROVED: u32 = 0x23A55A;
const DECLINED: u32 = 0xF23F43;

/// A request's message in the approvals channel, and what it shows.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Posted {
    channel: String,
    message: String,
    name: String,
    year: Option<i32>,
    poster: Option<String>,
    library: Option<String>,
    note: Option<String>,
    asked_by: String,
    decided_by: Option<String>,
}

fn key(request: i64) -> String {
    format!("approval:{request}")
}

impl Posted {
    async fn new(channel: String, request: &Request) -> Result<Self> {
        let asked_by = request.user.account().await?.map(|a| a.username).unwrap_or_else(|| "Someone".into());
        Ok(Self {
            channel,
            message: String::new(),
            name: request.name.clone(),
            year: request.year,
            poster: request.poster.clone(),
            library: request.library.as_ref().map(|l| l.to_string()),
            note: request.note.clone().filter(|n| !n.trim().is_empty()),
            asked_by,
            decided_by: None,
        })
    }

    fn message(&self, request: i64, state: RequestState) -> Message {
        let title = match self.year {
            Some(year) => format!("{} ({year})", self.name),
            None => self.name.clone(),
        };
        let mut embed = Embed::new().title(title).field("Asked by", &self.asked_by);
        if let Some(library) = &self.library {
            embed = embed.field("Library", library);
        }
        if let Some(note) = &self.note {
            embed = embed.wide_field("Note", note);
        }
        if let Some(poster) = &self.poster {
            embed = embed.thumbnail(poster);
        }

        let by = self.decided_by.as_ref().map(|by| format!(" by {by}")).unwrap_or_default();
        match state {
            RequestState::Pending => Message::new()
                .embed(embed.color(WAITING).footer("Waiting for a decision"))
                .button(Button::new(format!("approve:{request}"), "Approve").success())
                .button(Button::new(format!("decline:{request}"), "Decline").danger()),
            RequestState::Approved => Message::new().embed(embed.color(APPROVED).footer(format!("Approved{by}"))),
            RequestState::Declined => Message::new().embed(embed.color(DECLINED).footer(format!("Declined{by}"))),
        }
    }
}

/// Posts a new request, with buttons while it waits for a decision.
pub async fn created(discord: &Discord, request: Request) -> Result<()> {
    let Some(channel) = discord.config.approvals.clone() else { return Ok(()) };
    // It may have been approved by itself, or decided, since.
    let Some(now) = users::find_request(request.id).await? else { return Ok(()) };

    let mut posted = Posted::new(channel, &request).await?;
    posted.message = discord.bot.rest().send_message(&posted.channel, &posted.message(request.id, now.state)).await?;
    store::set(&key(request.id), &posted).await
}

/// Changes a request's message to say it was decided, or posts one saying so.
pub async fn decided(discord: &Discord, request: Request, approved: bool) -> Result<()> {
    let state = if approved { RequestState::Approved } else { RequestState::Declined };
    match store::get::<Posted>(&key(request.id)).await? {
        Some(posted) => {
            let message = posted.message(request.id, state);
            discord.bot.rest().edit_message(&posted.channel, &posted.message, &message).await
        },
        None => {
            let Some(channel) = discord.config.approvals.clone() else { return Ok(()) };
            let mut posted = Posted::new(channel, &request).await?;
            posted.message =
                discord.bot.rest().send_message(&posted.channel, &posted.message(request.id, state)).await?;
            store::set(&key(request.id), &posted).await
        },
    }
}

/// Approve or Decline was pressed, by someone whose linked account has to be able to manage
/// requests.
pub async fn pressed(discord: &Discord, ctx: &Context<Discord>, id: &str) -> Result<()> {
    let Some((verb, request)) = id.split_once(':') else { return Ok(()) };
    let approve = match verb {
        "approve" => true,
        "decline" => false,
        _ => return Ok(()),
    };
    let Ok(request) = request.parse::<i64>() else { return Ok(()) };

    if ctx.guild_id().is_none() || ctx.guild_id() != discord.config.guild {
        return ctx.reply_private("Requests can only be decided in the server they were posted in.").await;
    }
    let user = ctx.linked_user().await?;

    ctx.defer().await?;
    let decided = if approve { user.approve(request).await } else { user.decline(request).await };
    let made = match decided {
        Ok(made) => made,
        Err(e) if matches!(e.downcast_ref(), Some(HostError::Denied(_))) => {
            return ctx
                .reply_private("Only people who can manage requests on tinystream can approve or decline them.")
                .await;
        },
        Err(e) => return Err(e),
    };

    let Some(mut posted) = store::get::<Posted>(&key(request)).await? else { return Ok(()) };
    posted.decided_by = Some(ctx.author_name());
    store::set(&key(request), &posted).await?;
    ctx.update(posted.message(request, made.state)).await
}
