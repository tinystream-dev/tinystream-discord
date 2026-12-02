// SPDX-License-Identifier: AGPL-3.0-or-later

//! tinystream's official Discord bot: requests, invites and announcements, from a bot each admin
//! makes for their own server.

use tinystream::prelude::*;

#[derive(Settings)]
struct Config {
    /// Your bot's token, from the Bot page of your app in Discord's developer portal.
    token: Secret<String>,
}

struct Discord {
    #[expect(dead_code, reason = "the gateway connects with it")]
    config: Config,
}

#[export]
impl Extension for Discord {
    type Settings = Config;

    async fn start(config: Config) -> Result<Self> {
        Ok(Self { config })
    }
}
