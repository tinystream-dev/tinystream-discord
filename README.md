<div align="center">

# tinystream for Discord

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="assets/logo-inverted.svg">
  <img src="assets/logo.svg" alt="tinystream logo" width="128">
</picture>

Requests, invites and new episodes from your [tinystream](https://github.com/tinystream-dev/tinystream) server, right where your friends already talk.

[![Latest release](https://img.shields.io/github/v/release/tinystream-dev/tinystream-discord?sort=semver)](https://github.com/tinystream-dev/tinystream-discord/releases/latest)
[![License: AGPL v3](https://img.shields.io/badge/license-AGPL--3.0--or--later-blue.svg)](LICENSE)

</div>

## Features

- New episodes and movies announced in a channel for each library, one message per show, so a whole season is a single post.
- `/request` with autocomplete, going through each person's own tinystream permissions and limits.
- Approve and Decline buttons on requests that need a yes, for anyone who can manage requests.
- `/invite` for invite links, within what the person's account is allowed to give.
- Notifications in DMs: anyone can pick Discord for their tinystream notifications.
- Your own bot, not a shared one. It talks to Discord straight from your server, and nobody else's server is involved.

## Commands

Commands work in your server, in DMs with the bot, and anywhere else people add the bot to their own account.

| Command | What it does |
|---|---|
| `/link` | Connects your Discord account to your tinystream account, with a link only you see that works for 10 minutes. |
| `/unlink` | Disconnects them again. You can also do it from your tinystream settings. |
| `/request <title>` | Asks for a show or movie, suggesting titles as you type. Only you see the reply. |
| `/invite` | Makes an invite link to your tinystream server. |

Everything except `/link` needs a linked account, since the bot acts as you.

## Getting started

You'll need a tinystream server with extensions, and to be an admin on it.

1. **Make a bot.** In the [Discord Developer Portal](https://discord.com/developers/applications), make a new application. On its **Bot** page, reset the token and copy it; the bot doesn't need any privileged intents. On its **Installation** page, turn on both **Guild Install** (scopes `bot` and `applications.commands`, permissions **View Channels**, **Send Messages** and **Embed Links**) and **User Install**, then open the install link and add the bot to your Discord server.
2. **Install the extension.** In tinystream, go to **Settings → Extensions → Installed → Install**, and paste the link to the `.wasm` from the [latest release](https://github.com/tinystream-dev/tinystream-discord/releases/latest). tinystream shows who signed it and everything it asks for before anything is installed: releases are signed with the key `v22eTgqaK3jWffGoGLuyo3Q+UlkVbZKOlRs29tQi6CQ=`, and updates signed with any other need your OK.
3. **Set it up.** Open **Discord** under **Extensions**, paste the bot's token, and pick your Discord server, a channel for each library you want announced, and a channel for approvals. Libraries without a channel stay quiet.
4. **Link up.** Everyone runs `/link` once.

## Building

The extension is a WebAssembly component built with tinystream's [Rust SDK](https://github.com/tinystream-dev/tinystream/tree/main/extensions/sdk). With [rustup](https://rustup.rs) and `cargo-tinystream` installed:

```sh
cargo install --locked --git https://github.com/tinystream-dev/tinystream cargo-tinystream
cargo tinystream build
```

`cargo tinystream dev` installs it on a tinystream server and installs it again whenever its files change, and `cargo test` runs the tests against a fake tinystream and a fake Discord.

## Make your own bot

The bot is built on [`tinysdk-discord`](tinysdk-discord), a bot framework for tinystream extensions in this repository: a gateway that stays connected, slash commands made from functions, menus, buttons and a fake Discord for tests. Any extension can use it to be a Discord bot of its own.

## License

Released under the [AGPL-3.0-or-later](./LICENSE) open-source license, like tinystream itself. `tinysdk-discord` and the tinystream SDK are under the [MPL-2.0](tinysdk-discord/LICENSE), so bots built on them can use any license.
