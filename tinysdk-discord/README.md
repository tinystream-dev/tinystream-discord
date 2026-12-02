# tinysdk-discord

Discord bots as [tinystream](https://github.com/tinystream-dev/tinystream) extensions, on
[tinysdk](https://github.com/tinystream-dev/tinystream/tree/main/extensions/sdk).

tinystream owns every socket and timer, so a bot can't run a gateway client of its own, and
serenity and poise don't build for `wasm32-wasip2`. This crate is a bot framework built for that:
a gateway that keeps its connection up and resumes its session after drops, slash commands made
from functions, and replies, menus and buttons. Discord's types come from
[twilight-model](https://crates.io/crates/twilight-model).

```rust,ignore
use tinysdk::prelude::*;
use tinysdk::websocket::{Message as WsMessage, Socket};
use tinysdk_discord::prelude::*;
use tinysdk_discord::Context;

#[derive(Settings)]
struct Config {
    /// The bot's token, from Discord's developer portal.
    token: Secret<String>,
}

struct Greeter {
    bot: Bot<Greeter>,
}

#[export]
impl Extension for Greeter {
    type Settings = Config;

    async fn start(config: Config) -> Result<Self> {
        let bot = Bot::new(config.token.reveal().clone()).command(greet());
        bot.start();
        Ok(Self { bot })
    }
}

/// Says hi.
#[command]
async fn greet(
    ctx: &Context<Greeter>,
    #[description = "Who to greet"] name: String,
) -> Result<()> {
    ctx.reply(format!("Hi {name}!")).await
}

impl Handler for Greeter {}

// tinystream tells the extension about its connection and timers; the bot takes it from there.
#[export]
impl Sockets for Greeter {
    async fn received(&self, socket: Socket, message: WsMessage) -> Result<()> {
        self.bot.received(socket, message).await
    }

    async fn closed(&self, socket: Socket, code: u16, reason: &str) -> Result<()> {
        self.bot.closed(socket, code, reason).await
    }
}

#[export]
impl Timers for Greeter {
    async fn fired(&self, name: &str) -> Result<()> {
        self.bot.fired(name).await
    }
}
```

The bot needs these in the extension's `Cargo.toml`:

```toml
[package.metadata.tinystream]
http = ["discord.com"]
websocket = ["gateway.discord.gg", "*.discord.gg"]
store = true
```

## Commands

`#[command]` makes a slash command from an `async fn`. Its doc comment describes it, and every
parameter after `ctx` is an option, described with `#[description = "…"]`: `String`, integers,
`f64`, `bool`, or an `Option` of one for an option people can leave out. Options can have
`#[min = …]` and `#[max = …]`, and `#[autocomplete = function]` for suggestions as people type:

```rust,ignore
async fn names(ctx: &Autocomplete<Greeter>, typed: &str) -> Result<Vec<(String, String)>> {
    Ok(vec![("ada".into(), "Ada".into())])
}
```

Commands work everywhere: in servers that added the bot, in DMs with it, and anywhere for people who
added it to their own account.

## Answering

The [`Context`] answers with `reply`, which everyone in the channel sees, or `reply_private`, which
only the person who asked does. Discord waits three seconds for an answer, so slow commands
`defer_private` first and answer when they're ready.

- `ctx.pick(prompt, choices)` shows a menu only the person sees, and waits for what they pick.
  Answers after it replace the menu.
- `ctx.linked_user()` is the tinystream account linked to theirs, through tinysdk's `accounts`.
  When there isn't one, it tells them to link it with `/link` and returns [`Replied`], so `?` ends
  the command.
- Errors from tinystream, like a permission they don't have, are told to the person; others are
  logged, and they're told something went wrong.

Buttons made with `Button::new(id, label)` come back to [`Handler::button`] with their ID, even after
the extension restarts; `ctx.update` changes the message they're on.

## Testing

`testing::FakeDiscord` plays Discord against tinysdk's `TestHost`: it connects the bot, sends it
commands, suggestions, button presses and picks, and keeps everything the bot sent back.

```rust,ignore
#[tinysdk::test]
async fn greets() -> Result<()> {
    let host = TestHost::<Greeter>::new();
    let discord = FakeDiscord::new(&host);
    host.start(Config { token: Secret::new("x".into()) }).await?;
    discord.connect().await?;

    discord.command(&Person::new("1", "ada"), "greet", &[("name", json!("Bea"))]).await?;
    assert_eq!(discord.last_reply().text(), "Hi Bea!");
    Ok(())
}
```

## License

MPL-2.0, so bots can use any license.
