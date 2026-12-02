// SPDX-License-Identifier: MPL-2.0

use std::time::Duration;

use serde_json::{Value, json};
use tinysdk_discord::gateway::{Action, Gateway, URL};

fn sent(actions: &[Action]) -> Vec<Value> {
    let texts = actions.iter().filter_map(|a| match a {
        Action::Send(text) => Some(serde_json::from_str(text).unwrap()),
        _ => None,
    });
    texts.collect()
}

fn hello() -> String {
    json!({ "op": 10, "d": { "heartbeat_interval": 40000 } }).to_string()
}

fn ready(gateway: &mut Gateway) {
    let ready = json!({
        "op": 0, "s": 1, "t": "READY",
        "d": { "session_id": "abc", "resume_gateway_url": "wss://resume.discord.gg", "application": { "id": "100" } },
    });
    gateway.receive(&ready.to_string());
}

#[test]
fn identifies_and_beats() {
    let mut gateway = Gateway::new("secret", 1);
    assert_eq!(gateway.url(), URL);
    gateway.opened(0.25);

    let actions = gateway.receive(&hello());
    assert_eq!(actions[0], Action::Heartbeat { first: Duration::from_secs(10), every: Duration::from_secs(40) });
    let identify = &sent(&actions)[0];
    assert_eq!((identify["op"].clone(), identify["d"]["token"].clone()), (json!(2), json!("secret")));
    assert_eq!(identify["d"]["intents"], 1);

    ready(&mut gateway);
    assert_eq!(sent(&gateway.heartbeat()), [json!({ "op": 1, "d": 1 })]);
    // A beat Discord didn't acknowledge means the connection is gone.
    assert_eq!(gateway.heartbeat(), [Action::Close(4000)]);
    gateway.receive(r#"{"op": 11}"#);

    // Discord asking for a beat gets one at once.
    gateway.receive(r#"{"op": 11}"#);
    assert_eq!(sent(&gateway.receive(r#"{"op": 1, "d": null}"#)), [json!({ "op": 1, "d": 1 })]);
}

#[test]
fn hands_over_dispatches() {
    let mut gateway = Gateway::new("secret", 0);
    gateway.opened(0.0);
    gateway.receive(&hello());
    let actions = gateway.receive(r#"{"op": 0, "s": 2, "t": "INTERACTION_CREATE", "d": {"id": "5"}}"#);
    assert_eq!(actions, [Action::Dispatch { kind: "INTERACTION_CREATE".into(), data: json!({ "id": "5" }) }]);
}

#[test]
fn resumes_after_a_drop() {
    let mut gateway = Gateway::new("secret", 0);
    gateway.opened(0.0);
    gateway.receive(&hello());
    ready(&mut gateway);
    gateway.receive(r#"{"op": 0, "s": 7, "t": "MESSAGE_CREATE", "d": {}}"#);

    let again = gateway.closed(1006);
    assert_eq!(
        again,
        Action::Connect { url: "wss://resume.discord.gg/?v=10&encoding=json".into(), after: Duration::from_secs(1) }
    );
    gateway.opened(0.0);
    let resume = &sent(&gateway.receive(&hello()))[0];
    assert_eq!(resume, &json!({ "op": 6, "d": { "token": "secret", "session_id": "abc", "seq": 7 } }));

    // Each failure in a row waits twice as long, until the session is back.
    assert!(matches!(gateway.closed(1006), Action::Connect { after, .. } if after == Duration::from_secs(2)));
    assert!(matches!(gateway.failed(), Action::Connect { after, .. } if after == Duration::from_secs(4)));
    gateway.receive(r#"{"op": 0, "s": 8, "t": "RESUMED", "d": {}}"#);
    assert!(matches!(gateway.closed(1006), Action::Connect { after, .. } if after == Duration::from_secs(1)));
}

#[test]
fn starts_over_when_the_session_is_gone() {
    let mut gateway = Gateway::new("secret", 0);
    gateway.opened(0.0);
    gateway.receive(&hello());
    ready(&mut gateway);

    assert_eq!(gateway.receive(r#"{"op": 9, "d": false}"#), [Action::Close(4000)]);
    assert!(matches!(gateway.closed(4000), Action::Connect { url, .. } if url == URL));
    gateway.opened(0.0);
    assert_eq!(sent(&gateway.receive(&hello()))[0]["op"], 2);

    ready(&mut gateway);
    assert!(matches!(gateway.closed(4009), Action::Connect { url, .. } if url == URL));
}

#[test]
fn stops_when_discord_will_not_take_it() {
    let mut gateway = Gateway::new("wrong", 0);
    assert!(matches!(gateway.closed(4004), Action::Stop(reason) if reason.contains("token")));
    assert!(matches!(gateway.closed(4014), Action::Stop(reason) if reason.contains("intents")));
}
