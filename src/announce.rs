// SPDX-License-Identifier: AGPL-3.0-or-later

//! Announcing what came into the libraries: one message per show, in the channel set for its
//! library.

use tinysdk::events::{Episode, Imported};
use tinysdk::library::{self, ItemKind};
use tinysdk::{Result, server};
use tinysdk_discord::{Button, Embed, Message};

use crate::Discord;

/// Announces a batch of imports, which are of one show.
pub async fn imported(discord: &Discord, imports: Vec<Imported>) -> Result<()> {
    if discord.config.guild.is_none() {
        return Ok(());
    }

    // The same show's name can be in more than one library.
    let mut libraries: Vec<&str> = imports.iter().map(|i| i.library.name()).collect();
    libraries.sort_unstable();
    libraries.dedup();
    for name in libraries {
        let Some(channel) = discord.config.channels.get(name) else { continue };
        let these: Vec<&Imported> = imports.iter().filter(|i| i.library.name() == name).collect();
        discord.bot.rest().send_message(channel, &message(&these).await?).await?;
    }
    Ok(())
}

async fn message(imports: &[&Imported]) -> Result<Message> {
    let first = imports[0];
    let item = match imports.iter().find_map(|i| i.item) {
        Some(id) => library::item(id).await?,
        None => None,
    };
    let episodes: Vec<Episode> = imports.iter().flat_map(|i| i.episodes.iter().copied()).collect();

    let title = match &item {
        Some(item) => match item.year {
            Some(year) => format!("{} ({year})", item.title),
            None => item.title.clone(),
        },
        None => first.show.clone(),
    };
    let what = match (&item, Episode::label(&episodes)) {
        (_, label) if !label.is_empty() => format!("New: {label}"),
        (Some(item), _) if item.kind == ItemKind::Movie => "New movie".to_string(),
        _ => "New".to_string(),
    };

    let mut embed = Embed::new().title(title).description(what).field("Library", first.library.name());
    if let Some(poster) = item.as_ref().and_then(|i| i.poster.as_ref()) {
        embed = embed.thumbnail(poster);
    }
    let link =
        item.as_ref().and_then(|i| Some(server::public_url()?.join(&format!("title/{}", i.id)).ok()?.to_string()));
    let mut message = Message::new();
    if let Some(link) = link {
        embed = embed.url(&link);
        message = message.button(Button::link("Open in tinystream", link));
    }
    Ok(message.embed(embed))
}
