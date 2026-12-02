// SPDX-License-Identifier: MPL-2.0

//! Discord bots as tinystream extensions.

mod bot;
mod command;
mod context;
pub mod gateway;
mod message;
pub mod rest;

pub use tinysdk_discord_macros::command;
pub use twilight_model as model;

pub use crate::bot::{Bot, Handler};
pub use crate::command::{Arg, Choice, Command, Param, ParamKind};
pub use crate::context::{Autocomplete, Context, Replied};
pub use crate::message::{Button, ButtonStyle, Embed, Message};
pub use crate::rest::{DiscordError, Rest};

/// Everything most bots use, in one import.
pub mod prelude {
    pub use crate::{Autocomplete, Bot, Button, Choice, Context, Embed, Handler, Message, Replied, command};
}
