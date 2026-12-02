// SPDX-License-Identifier: MPL-2.0

//! Discord bots as tinystream extensions.

pub mod gateway;
mod message;
pub mod rest;

pub use crate::message::{Button, ButtonStyle, Embed, Message};
pub use crate::rest::{DiscordError, Rest};
