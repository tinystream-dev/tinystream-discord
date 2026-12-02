// SPDX-License-Identifier: MPL-2.0

//! Slash commands, which [`#[command]`](crate::command) makes from functions.

use std::pin::Pin;

use serde_json::{Map, Value, json};
use twilight_model::application::interaction::application_command::CommandOptionValue;

use crate::context::{Autocomplete, Context};
use crate::message::cut;

#[doc(hidden)]
pub type Boxed<T> = Pin<Box<dyn Future<Output = T>>>;

#[doc(hidden)]
pub type Suggest<T> = fn(Autocomplete<T>) -> Boxed<tinysdk::Result<Vec<Choice>>>;

/// A slash command, made by [`#[command]`](crate::command). It works everywhere: in servers that
/// added the bot, in DMs with it, and anywhere for people who added it to their account.
pub struct Command<T> {
    pub name: &'static str,
    pub description: String,
    pub params: Vec<Param>,
    #[doc(hidden)]
    pub run: fn(std::rc::Rc<Context<T>>) -> Boxed<tinysdk::Result<()>>,
    #[doc(hidden)]
    pub autocomplete: Option<Suggest<T>>,
}

impl<T> Command<T> {
    /// The command as Discord registers it.
    pub fn to_json(&self) -> Value {
        json!({
            "type": 1,
            "name": self.name,
            "description": cut(self.description.clone(), 100),
            "options": self.params.iter().map(Param::to_json).collect::<Vec<_>>(),
            // Installed to a server or to an account; in servers, DMs with the bot, and other DMs.
            "integration_types": [0, 1],
            "contexts": [0, 1, 2],
        })
    }
}

/// What kind of value a parameter takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamKind {
    String = 3,
    Integer = 4,
    Boolean = 5,
    Number = 10,
}

/// A command's parameter.
#[derive(Debug, Clone, PartialEq)]
pub struct Param {
    pub name: &'static str,
    pub description: String,
    pub kind: ParamKind,
    pub required: bool,
    /// Whether Discord asks the bot for suggestions as it's typed.
    pub autocomplete: bool,
    pub min: Option<f64>,
    pub max: Option<f64>,
}

impl Param {
    /// A parameter of type `A`.
    pub fn of<A: Arg>(name: &'static str, description: &str) -> Self {
        let (min, max) = A::bounds();
        Self {
            name,
            description: description.into(),
            kind: A::KIND,
            required: A::REQUIRED,
            autocomplete: false,
            min,
            max,
        }
    }

    pub fn autocomplete(mut self, autocomplete: bool) -> Self {
        self.autocomplete = autocomplete;
        self
    }

    pub fn min(mut self, min: Option<f64>) -> Self {
        self.min = min.or(self.min);
        self
    }

    pub fn max(mut self, max: Option<f64>) -> Self {
        self.max = max.or(self.max);
        self
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        out.insert("type".into(), json!(self.kind as u8));
        out.insert("name".into(), json!(self.name));
        out.insert("description".into(), json!(cut(self.description.clone(), 100)));
        out.insert("required".into(), json!(self.required));
        if self.autocomplete {
            out.insert("autocomplete".into(), json!(true));
        }
        let (min, max) = match self.kind {
            ParamKind::String => ("min_length", "max_length"),
            _ => ("min_value", "max_value"),
        };
        if let Some(n) = self.min {
            out.insert(min.into(), number(self.kind, n));
        }
        if let Some(n) = self.max {
            out.insert(max.into(), number(self.kind, n));
        }
        Value::Object(out)
    }
}

fn number(kind: ParamKind, n: f64) -> Value {
    match kind {
        ParamKind::Number => json!(n),
        _ => json!(n as i64),
    }
}

/// A type a command's parameter can have: `String`, integers, `f64`, `bool`, and `Option`s of
/// them, which can be left out.
pub trait Arg: Sized {
    #[doc(hidden)]
    const KIND: ParamKind;
    #[doc(hidden)]
    const REQUIRED: bool = true;

    #[doc(hidden)]
    fn bounds() -> (Option<f64>, Option<f64>) {
        (None, None)
    }

    #[doc(hidden)]
    fn from_value(value: Option<&CommandOptionValue>) -> Result<Self, String>;
}

impl Arg for String {
    const KIND: ParamKind = ParamKind::String;

    fn from_value(value: Option<&CommandOptionValue>) -> Result<Self, String> {
        match value {
            Some(CommandOptionValue::String(s) | CommandOptionValue::Focused(s, _)) => Ok(s.clone()),
            _ => Err("should be text".into()),
        }
    }
}

impl Arg for bool {
    const KIND: ParamKind = ParamKind::Boolean;

    fn from_value(value: Option<&CommandOptionValue>) -> Result<Self, String> {
        match value {
            Some(CommandOptionValue::Boolean(b)) => Ok(*b),
            _ => Err("should be true or false".into()),
        }
    }
}

impl Arg for f64 {
    const KIND: ParamKind = ParamKind::Number;

    fn from_value(value: Option<&CommandOptionValue>) -> Result<Self, String> {
        match value {
            Some(CommandOptionValue::Number(n)) => Ok(*n),
            Some(CommandOptionValue::Integer(n)) => Ok(*n as f64),
            _ => Err("should be a number".into()),
        }
    }
}

macro_rules! integers {
    ($($t:ty),*) => {$(
        impl Arg for $t {
            const KIND: ParamKind = ParamKind::Integer;

            fn bounds() -> (Option<f64>, Option<f64>) {
                // Discord's integers stop at 2^53.
                let max = (<$t>::MAX as f64).min(9_007_199_254_740_991.0);
                let min = (<$t>::MIN as f64).max(-9_007_199_254_740_991.0);
                (Some(min), Some(max))
            }

            fn from_value(value: Option<&CommandOptionValue>) -> Result<Self, String> {
                match value {
                    Some(CommandOptionValue::Integer(n)) => <$t>::try_from(*n).map_err(|_| "is out of range".into()),
                    _ => Err("should be a whole number".into()),
                }
            }
        }
    )*};
}

integers!(i64, i32, u32, u16, u8);

impl<A: Arg> Arg for Option<A> {
    const KIND: ParamKind = A::KIND;
    const REQUIRED: bool = false;

    fn bounds() -> (Option<f64>, Option<f64>) {
        A::bounds()
    }

    fn from_value(value: Option<&CommandOptionValue>) -> Result<Self, String> {
        match value {
            None => Ok(None),
            Some(value) => A::from_value(Some(value)).map(Some),
        }
    }
}

/// A suggestion for a parameter, from an autocomplete function: what's filled in, and what's
/// shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub value: String,
    pub name: String,
}

impl Choice {
    pub fn new(value: impl Into<String>, name: impl Into<String>) -> Self {
        Self { value: value.into(), name: name.into() }
    }

    pub(crate) fn to_json(&self) -> Value {
        json!({ "name": cut(self.name.clone(), 100), "value": self.value })
    }
}

impl<V: Into<String>, N: Into<String>> From<(V, N)> for Choice {
    fn from((value, name): (V, N)) -> Self {
        Self::new(value, name)
    }
}

impl From<String> for Choice {
    fn from(value: String) -> Self {
        Self { name: value.clone(), value }
    }
}

impl From<&str> for Choice {
    fn from(value: &str) -> Self {
        Self::new(value, value)
    }
}
