// SPDX-License-Identifier: MPL-2.0

use std::time::Duration;

use serde_json::json;
use tinysdk::accounts::Identity;
use tinysdk::testing::TestHost;
use tinysdk::websocket::{Message as WsMessage, Socket};
use tinysdk::{Extension, HostError, Result, Settings, Sockets, Timers, export};
use tinysdk_discord::prelude::*;
use tinysdk_discord::testing::{FakeDiscord, Person};

#[derive(Settings)]
struct Config {
    token: String,
}

struct Echo {
    bot: Bot<Echo>,
}

#[export]
impl Extension for Echo {
    type Settings = Config;

    async fn start(config: Config) -> Result<Self> {
        let bot = Bot::new(config.token).commands([greet(), color(), whoami(), fail()]);
        bot.start();
        Ok(Self { bot })
    }
}

#[export]
impl Sockets for Echo {
    async fn received(&self, socket: Socket, message: WsMessage) -> Result<()> {
        self.bot.received(socket, message).await
    }

    async fn closed(&self, socket: Socket, code: u16, reason: &str) -> Result<()> {
        self.bot.closed(socket, code, reason).await
    }
}

#[export]
impl Timers for Echo {
    async fn fired(&self, name: &str) -> Result<()> {
        self.bot.fired(name).await
    }
}

impl Handler for Echo {
    async fn button(&self, ctx: &Context<Self>, id: &str) -> Result<()> {
        if let Some(n) = id.strip_prefix("wave:") {
            ctx.update(format!("{} waved {n}", ctx.author_name())).await?;
        }
        Ok(())
    }
}

/// Says hi.
#[command]
async fn greet(
    ctx: &Context<Echo>,
    #[description = "Who to greet"]
    #[autocomplete = names]
    name: String,
    #[description = "How many times"]
    #[min = 1]
    #[max = 3]
    times: Option<u32>,
) -> Result<()> {
    let greeting = vec![format!("hi {name}"); times.unwrap_or(1) as usize].join(", ");
    ctx.reply(Message::text(greeting).button(Button::new("wave:1", "Wave"))).await
}

async fn names(_: &Autocomplete<Echo>, typed: &str) -> Result<Vec<(String, String)>> {
    let names = ["ada", "bea", "ben"].into_iter().filter(|n| n.starts_with(typed));
    Ok(names.map(|n| (n.to_string(), n.to_uppercase())).collect())
}

/// Picks a color.
#[command]
async fn color(ctx: &Context<Echo>) -> Result<()> {
    match ctx.pick("Which one?", [("red", "Red"), ("blue", "Blue")]).await? {
        Some(color) => ctx.reply_private(format!("you picked {color}")).await,
        None => Ok(()),
    }
}

/// Says who you are on tinystream.
#[command]
async fn whoami(ctx: &Context<Echo>) -> Result<()> {
    let user = ctx.linked_user().await?;
    let account = user.account().await?.unwrap();
    ctx.reply_private(format!("you're {}", account.username)).await
}

/// Fails.
#[command]
async fn fail(_: &Context<Echo>) -> Result<()> {
    Err(HostError::Refused("not today".into()).into())
}

async fn connected(host: &TestHost<Echo>) -> Result<FakeDiscord<'_, Echo>> {
    let discord = FakeDiscord::new(host);
    host.start(Config { token: "secret".into() }).await?;
    discord.connect().await?;
    Ok(discord)
}

#[tinysdk::test]
async fn registers_its_commands() -> Result<()> {
    let host = TestHost::<Echo>::new();
    let discord = connected(&host).await?;

    let commands = discord.registered().unwrap();
    let names: Vec<&str> = commands.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["greet", "color", "whoami", "fail"]);
    let greet = &commands[0];
    assert_eq!(greet["description"], "Says hi.");
    assert_eq!(greet["contexts"], json!([0, 1, 2]));
    assert_eq!(
        greet["options"][0],
        json!({ "type": 3, "name": "name", "description": "Who to greet", "required": true, "autocomplete": true })
    );
    assert_eq!(
        (greet["options"][1]["min_value"].clone(), greet["options"][1]["max_value"].clone()),
        (json!(1), json!(3))
    );
    assert_eq!(greet["options"][1]["required"], false);
    assert!(host.logged("connected to Discord as tinybot"));

    // Unchanged commands aren't registered again.
    host.start(Config { token: "secret".into() }).await?;
    let discord = FakeDiscord::new(&host);
    discord.connect().await?;
    let puts = discord.sent().into_iter().filter(|s| s.method == "PUT").count();
    assert_eq!(puts, 1);
    Ok(())
}

#[tinysdk::test]
async fn runs_commands_with_their_options() -> Result<()> {
    let host = TestHost::<Echo>::new();
    let discord = connected(&host).await?;
    let ada = Person::new("1", "ada");

    discord.command(&ada, "greet", &[("name", json!("bea")), ("times", json!(2))]).await?;
    let reply = discord.last_reply();
    assert_eq!((reply.kind(), reply.text(), reply.private()), (Some(4), "hi bea, hi bea".to_string(), false));
    assert!(reply.path.starts_with("/interactions/"));
    assert_eq!(reply.buttons(), ["wave:1"]);
    assert_eq!(reply.message()["allowed_mentions"], json!({ "parse": [] }));

    discord.press(&ada, "wave:1").await?;
    let update = discord.last_reply();
    assert_eq!((update.kind(), update.text()), (Some(7), "ada waved 1".to_string()));

    // Buttons nothing answers are acknowledged quietly.
    discord.press(&ada, "nothing").await?;
    assert_eq!(discord.last_reply().kind(), Some(6));
    Ok(())
}

#[tinysdk::test]
async fn suggests_as_people_type() -> Result<()> {
    let host = TestHost::<Echo>::new();
    let discord = connected(&host).await?;

    let suggestions = discord.autocomplete(&Person::new("1", "ada"), "greet", "name", "b").await?;
    assert_eq!(suggestions, [("bea".into(), "BEA".into()), ("ben".into(), "BEN".into())]);
    Ok(())
}

#[tinysdk::test]
async fn waits_for_a_pick() -> Result<()> {
    let host = TestHost::<Echo>::new();
    let discord = connected(&host).await?;
    let ada = Person::new("1", "ada");

    discord.command(&ada, "color", &[]).await?;
    let menu = discord.last_reply();
    assert_eq!((menu.choices(), menu.private()), (vec!["red".to_string(), "blue".to_string()], true));

    discord.pick(&ada, "blue").await?;
    let answer = discord.last_reply();
    // The answer replaces the menu.
    assert_eq!((answer.kind(), answer.text()), (Some(7), "you picked blue".to_string()));

    discord.command(&ada, "color", &[]).await?;
    discord.advance(Duration::from_secs(5 * 60)).await?;
    let late = discord.last_reply();
    assert_eq!((late.method.as_str(), late.text()), ("PATCH", "That took too long; try again.".to_string()));
    assert!(late.path.ends_with("/messages/@original"));
    discord.pick(&ada, "red").await?;
    assert_eq!(discord.last_reply().text(), "That menu isn't waiting anymore; try again.");
    Ok(())
}

#[tinysdk::test]
async fn knows_linked_accounts() -> Result<()> {
    let host = TestHost::<Echo>::new();
    let discord = connected(&host).await?;
    let ada = Person::new("1", "ada");

    discord.command(&ada, "whoami", &[]).await?;
    let reply = discord.last_reply();
    assert_eq!((reply.text(), reply.private()), ("Link your account first, with `/link`.".to_string(), true));

    let user = host.add_user("ada.tiny", false);
    host.link(Identity::new("1", "ada"), user);
    discord.command(&ada, "whoami", &[]).await?;
    assert_eq!(discord.last_reply().text(), "you're ada.tiny");
    Ok(())
}

#[tinysdk::test]
async fn says_what_went_wrong() -> Result<()> {
    let host = TestHost::<Echo>::new();
    let discord = connected(&host).await?;

    discord.command(&Person::new("1", "ada"), "fail", &[]).await?;
    let reply = discord.last_reply();
    assert_eq!((reply.text(), reply.private()), ("Not today.".to_string(), true));
    assert!(host.logged("/fail failed: not today"));
    Ok(())
}

#[tinysdk::test]
async fn reconnects_and_resumes() -> Result<()> {
    let host = TestHost::<Echo>::new();
    let discord = connected(&host).await?;

    let socket = discord.socket().unwrap();
    host.hang_up(socket, 1006, "gone").await?;
    host.advance(Duration::from_secs(1)).await;
    let connection = host.connections().pop().unwrap();
    assert_eq!(connection.url, "wss://gateway-resume.discord.gg/?v=10&encoding=json");

    host.receive(connection.socket, json!({ "op": 10, "d": { "heartbeat_interval": 41250 } }).to_string()).await?;
    let resume = host.connections().pop().unwrap().sent.pop().unwrap();
    let resume: serde_json::Value = serde_json::from_str(resume.as_text().unwrap())?;
    assert_eq!(resume["op"], 6);
    assert_eq!(resume["d"]["session_id"], "session");
    Ok(())
}

#[tinysdk::test]
async fn beats_on_a_timer() -> Result<()> {
    let host = TestHost::<Echo>::new();
    let _discord = connected(&host).await?;

    host.advance(Duration::from_millis(41250)).await;
    let beats =
        host.connections()[0].sent.iter().filter(|m| m.as_text().is_some_and(|t| t.contains("\"op\":1"))).count();
    assert!(beats >= 1);
    Ok(())
}
