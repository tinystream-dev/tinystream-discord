// SPDX-License-Identifier: AGPL-3.0-or-later

//! The slash commands: `/link`, `/unlink`, `/request` and `/invite`.

use std::pin::Pin;
use std::task::Poll;
use std::time::Duration;

use tinysdk::accounts::{self, Identity};
use tinysdk::library::{self, LibraryKind, Provider};
use tinysdk::metadata::{self, Title};
use tinysdk::users::{NewInvite, NewRequest, RequestState};
use tinysdk::{Result, timers, view};
use tinysdk_discord::prelude::*;

use crate::Discord;

/// Suggestions and searches kept for `/request` before they're forgotten.
const MOST_SUGGESTED: usize = 500;
/// How long suggestions wait for the providers: Discord takes them for three seconds after
/// someone typed, and answering takes some of that.
const SUGGESTING: Duration = Duration::from_secs(2);
/// How long suggestions wait for someone to type more first.
const SETTLING: Duration = Duration::from_millis(300);

/// Links your Discord account to your tinystream account.
#[command]
pub async fn link(ctx: &Context<Discord>) -> Result<()> {
    let url = accounts::link_url(Identity::new(ctx.author_id(), ctx.author_username())).await?;
    let message = Message::text(
        "Open this link while you're signed in to tinystream to link your account. It works once, for 10 minutes.",
    )
    .button(Button::link("Link my account", url));
    ctx.reply_private(message).await
}

/// Unlinks your Discord account from tinystream.
#[command]
pub async fn unlink(ctx: &Context<Discord>) -> Result<()> {
    match accounts::user_of(&ctx.author_id()).await? {
        Some(user) => {
            accounts::unlink(user).await?;
            view::changed(user);
            ctx.reply_private("Your Discord account isn't linked to tinystream anymore.").await
        },
        None => ctx.reply_private("Your Discord account isn't linked to tinystream.").await,
    }
}

/// Asks for a show or movie.
#[command]
pub async fn request(
    ctx: &Context<Discord>,
    #[description = "What it's called"]
    #[autocomplete = titles]
    title: String,
) -> Result<()> {
    let user = ctx.linked_user().await?;

    let suggested = ctx.data().suggested.borrow().get(&title).cloned();
    let title = match suggested {
        Some(found) => found,
        // Suggestions are forgotten when the extension restarts.
        None if title.contains(':') => return ctx.reply_private("Pick the title from the suggestions again.").await,
        // What was typed, without picking a suggestion.
        None => match search(&title, None).await?.0.into_iter().next() {
            Some(found) => found,
            None => return ctx.reply_private(format!("Nothing called {title} came up.")).await,
        },
    };

    let libraries = requestable(Some(title.provider)).await?;
    let library = match libraries.as_slice() {
        [] => return ctx.reply_private(format!("No library takes titles from {}.", provider(title.provider))).await,
        [one] => one.clone(),
        several => {
            let prompt = format!("Which library should {} go in?", named(&title));
            match ctx.pick(prompt, several.iter().map(|l| (l.clone(), l.clone()))).await? {
                Some(library) => library,
                None => return Ok(()),
            }
        },
    };

    ctx.defer_private().await?;
    let made = user.request(NewRequest::new(&library, &title)).await?;
    let text = match made.state {
        RequestState::Pending => {
            format!("Asked for **{}** in {library}. You'll hear when it's approved.", named(&title))
        },
        RequestState::Approved => format!("**{}** is on its way to {library}.", named(&title)),
        RequestState::Declined => format!("Your request for **{}** was declined.", named(&title)),
    };
    let mut embed = Embed::new().description(text);
    if let Some(poster) = &title.poster {
        embed = embed.thumbnail(poster);
    }
    ctx.reply_private(embed).await
}

/// Suggests titles the libraries' providers know, as people type.
async fn titles(ctx: &Autocomplete<Discord>, typed: &str) -> Result<Vec<Choice>> {
    if typed.trim().chars().count() < 2 {
        return Ok(Vec::new());
    }
    let key = typed.trim().to_lowercase();
    let cached = ctx.data().searched.borrow().get(&key).cloned();
    let found = match cached {
        Some(found) => found,
        None => {
            // Discord asks again with each letter typed: only what's typed last is looked up.
            let asked = {
                let mut typing = ctx.data().typing.borrow_mut();
                let count = typing.entry(ctx.author_id()).or_default();
                *count += 1;
                *count
            };
            timers::sleep(SETTLING).await;
            if ctx.data().typing.borrow().get(&ctx.author_id()) != Some(&asked) {
                return Ok(Vec::new());
            }

            let (found, complete) = search(typed, Some(SUGGESTING - SETTLING)).await?;
            // Typing and deleting asks again for what was just shown.
            if complete {
                let mut searched = ctx.data().searched.borrow_mut();
                if searched.len() > MOST_SUGGESTED {
                    searched.clear();
                }
                searched.insert(key, found.clone());
            }
            found
        },
    };

    let mut suggested = ctx.data().suggested.borrow_mut();
    if suggested.len() > MOST_SUGGESTED {
        suggested.clear();
    }
    let choices = found.into_iter().take(25).map(|title| {
        let value = format!("{}:{}", provider(title.provider).to_lowercase(), title.id);
        let choice = Choice::new(value.clone(), named(&title));
        suggested.insert(value, title);
        choice
    });
    Ok(choices.collect())
}

/// Titles matching `query`, from each provider a library takes titles from, searched together,
/// and whether every provider answered: with `within`, those that took longer are left out.
async fn search(query: &str, within: Option<Duration>) -> Result<(Vec<Title>, bool)> {
    let libraries = library::libraries().await?;
    let mut providers: Vec<(Provider, String)> = Vec::new();
    for info in libraries.iter().filter(|l| l.kind == LibraryKind::Video) {
        if let Some(provider) = info.provider.filter(|p| !providers.iter().any(|(seen, _)| seen == p)) {
            providers.push((provider, info.name.to_string()));
        }
    }

    let query = query.trim().to_string();
    let searches: Vec<Search> = providers
        .into_iter()
        .map(|(_, library)| {
            let query = query.clone();
            Box::pin(async move { metadata::find_titles(&library, &query).await }) as Search
        })
        .collect();
    let (answers, complete) = gather(searches, within).await;

    let mut titles = Vec::new();
    let mut failed = None;
    for answer in answers.into_iter().flatten() {
        match answer {
            Ok(found) => titles.extend(found.into_iter().take(12)),
            Err(e) => failed = Some(e),
        }
    }
    match failed {
        Some(e) if titles.is_empty() => Err(e),
        _ => Ok((titles, complete)),
    }
}

type Search = Pin<Box<dyn Future<Output = Result<Vec<Title>>>>>;

/// What each search gave, waiting `within` at most for them, and whether they all finished.
async fn gather(searches: Vec<Search>, within: Option<Duration>) -> (Vec<Option<Result<Vec<Title>>>>, bool) {
    let mut answers: Vec<Option<Result<Vec<Title>>>> = searches.iter().map(|_| None).collect();
    let mut pending: Vec<Option<Search>> = searches.into_iter().map(Some).collect();
    let mut deadline = within.map(|d| Box::pin(timers::sleep(d)));

    let complete = std::future::poll_fn(|cx| {
        for (search, answer) in pending.iter_mut().zip(answers.iter_mut()) {
            if let Some(future) = search
                && let Poll::Ready(found) = future.as_mut().poll(cx)
            {
                *answer = Some(found);
                *search = None;
            }
        }
        if pending.iter().all(Option::is_none) {
            return Poll::Ready(true);
        }
        let late = deadline.as_mut().is_some_and(|deadline| deadline.as_mut().poll(cx).is_ready());
        if late { Poll::Ready(false) } else { Poll::Pending }
    })
    .await;
    (answers, complete)
}

/// The video libraries that take titles from `provider`, or from any provider.
async fn requestable(provider: Option<Provider>) -> Result<Vec<String>> {
    let libraries = library::libraries().await?.into_iter().filter(|l| l.kind == LibraryKind::Video);
    let fitting = libraries.filter(|l| l.provider.is_some() && (provider.is_none() || l.provider == provider));
    Ok(fitting.map(|l| l.name.to_string()).collect())
}

fn provider(provider: Provider) -> &'static str {
    match provider {
        Provider::Anilist => "AniList",
        Provider::Tmdb => "TMDB",
    }
}

fn named(title: &Title) -> String {
    match title.year {
        Some(year) => format!("{} ({year})", title.name),
        None => title.name.clone(),
    }
}

/// Makes an invite link to tinystream.
#[command]
pub async fn invite(
    ctx: &Context<Discord>,
    #[description = "How many people can use it, 1 if you leave it out"]
    #[min = 1]
    #[max = 100]
    uses: Option<u32>,
    #[description = "How many days it works, 7 if you leave it out"]
    #[min = 1]
    #[max = 30]
    days: Option<u32>,
    #[description = "Let the people it brings in see only this library"]
    #[autocomplete = libraries]
    library: Option<String>,
) -> Result<()> {
    let user = ctx.linked_user().await?;
    let mut invite = NewInvite::new(format!("From Discord, by {}", ctx.author_username()))
        .uses(uses.unwrap_or(1))
        .hours(days.unwrap_or(7) * 24);
    if let Some(library) = &library {
        invite = invite.libraries([library.clone()]);
    }

    ctx.defer_private().await?;
    let made = user.invite(invite).await?;
    let only = library.map(|l| format!(", to see only {l}")).unwrap_or_default();
    let text = format!("Here's your invite{only}. It works until <t:{}:f>:\n{}", made.expires_at, made.url);
    ctx.reply_private(Message::text(text).button(Button::link("Open the invite", made.url))).await
}

/// Suggests the libraries.
async fn libraries(_: &Autocomplete<Discord>, typed: &str) -> Result<Vec<String>> {
    let typed = typed.to_lowercase();
    let all = library::libraries().await?.into_iter().map(|l| l.name.to_string());
    Ok(all.filter(|name| name.to_lowercase().contains(&typed)).collect())
}
