// SPDX-License-Identifier: AGPL-3.0-or-later

use std::time::Duration;

use serde_json::json;
use tinysdk::accounts::{self, Identity};
use tinysdk::events::{Episode, Event, Imported, Request};
use tinysdk::form::{Choice as FormChoice, Each, Kind};
use tinysdk::library::{Item, ItemKind, LibraryKind, Provider};
use tinysdk::metadata::Title;
use tinysdk::testing::TestHost;
use tinysdk::users::RequestState;
use tinysdk::{Library, Map, Notification, Result, Secret, User};
use tinysdk_discord::testing::{FakeDiscord, Person};

use crate::{Act, Config, Discord};

fn config() -> Config {
    Config {
        token: Secret::new("secret".into()),
        guild: Some("10".into()),
        channels: Map::from_iter([(Library::new("Anime"), "20".to_string())]),
        approvals: Some("30".into()),
    }
}

/// A running bot, connected to Discord, on a tinystream with an AniList library and two TMDB
/// ones, of which only Anime is announced.
async fn running(host: &TestHost<Discord>) -> Result<FakeDiscord<'_, Discord>> {
    host.add_library("Anime", LibraryKind::Video, Some(Provider::Anilist));
    host.add_library("Movies", LibraryKind::Video, Some(Provider::Tmdb));
    host.add_library("Shows", LibraryKind::Video, Some(Provider::Tmdb));
    host.add_library("Music", LibraryKind::Music, None);
    let discord = FakeDiscord::new(host);
    host.start(config()).await?;
    discord.connect().await?;
    Ok(discord)
}

fn linked(host: &TestHost<Discord>, person: &Person) -> User {
    let user = host.add_user(&format!("{}.tiny", person.name), false);
    host.link(Identity::new(&person.id, &person.name), user);
    user
}

fn frieren() -> Title {
    Title {
        provider: Provider::Anilist,
        id: "154587".into(),
        name: "Frieren".into(),
        year: Some(2023),
        overview: None,
        poster: Some("https://img.example/frieren.jpg".into()),
    }
}

fn imported(library: &str, item: Option<i64>, episode: u32) -> Event {
    Event::Imported(Imported {
        library: Library::new(library),
        show: "Frieren".into(),
        item,
        episodes: vec![Episode { season: 1, number: episode }],
    })
}

fn channel_posts(discord: &FakeDiscord<'_, Discord>) -> usize {
    discord.sent().iter().filter(|s| s.method == "POST" && s.path.starts_with("/channels/")).count()
}

#[tinysdk::test]
async fn registers_its_commands() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;

    let commands = discord.registered().unwrap();
    let names: Vec<&str> = commands.as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["link", "unlink", "request", "invite"]);
    Ok(())
}

#[tinysdk::test]
async fn announces_a_season_as_one_message() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    let item = host.add(Item {
        id: 0,
        library: Library::new("Anime"),
        kind: ItemKind::Show,
        title: "Frieren".into(),
        year: Some(2023),
        overview: None,
        poster: Some("https://img.example/frieren.jpg".into()),
        provider: Some(Provider::Anilist),
        provider_id: Some("154587".into()),
    });

    for episode in 1..=12 {
        host.emit(imported("Anime", Some(item), episode)).await?;
        discord.advance(Duration::from_secs(60)).await?;
    }
    assert_eq!(channel_posts(&discord), 0);
    discord.advance(Duration::from_secs(5 * 60)).await?;

    let posts = discord.posted("20");
    assert_eq!(posts.len(), 1);
    assert_eq!(posts[0].text(), "Frieren (2023)\nNew: S01E01–E12\nLibrary: Anime");
    let embed = &posts[0].body["embeds"][0];
    assert_eq!(embed["url"], format!("https://tinystream.test/title/{item}"));
    assert_eq!(embed["thumbnail"]["url"], "https://img.example/frieren.jpg");
    assert_eq!(posts[0].buttons(), [format!("https://tinystream.test/title/{item}")]);
    Ok(())
}

#[tinysdk::test]
async fn keeps_unmapped_libraries_quiet() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;

    host.emit(imported("Shows", None, 1)).await?;
    discord.advance(Duration::from_secs(31 * 60)).await?;
    assert_eq!(channel_posts(&discord), 0);

    // Nothing is announced without a server, either.
    host.start(Config { guild: None, ..config() }).await?;
    let discord = FakeDiscord::new(&host);
    discord.connect().await?;
    host.emit(imported("Anime", None, 1)).await?;
    discord.advance(Duration::from_secs(31 * 60)).await?;
    assert_eq!(channel_posts(&discord), 0);
    Ok(())
}

#[tinysdk::test]
async fn requests_for_linked_people() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    host.add_title("Anime", frieren());
    let ada = Person::new("1", "ada");

    discord.command(&ada, "request", &[("title", json!("Frieren"))]).await?;
    let reply = discord.last_reply();
    assert_eq!((reply.text(), reply.private()), ("Link your account first, with `/link`.".to_string(), true));
    assert!(host.title_requests().is_empty());

    let user = linked(&host, &ada);
    let suggestions = discord.autocomplete(&ada, "request", "title", "fri").await?;
    assert_eq!(suggestions, [("anilist:154587".to_string(), "Frieren (2023)".to_string())]);
    discord.command(&ada, "request", &[("title", json!("anilist:154587"))]).await?;

    let (who, request) = host.title_requests().pop().unwrap();
    assert_eq!((who, request.library.as_str(), request.title_id.as_str()), (user, "Anime", "154587"));
    let reply = discord.last_reply();
    assert_eq!(reply.text(), "Asked for **Frieren (2023)** in Anime. You'll hear when it's approved.");
    assert!(reply.private());
    Ok(())
}

#[tinysdk::test]
async fn looks_up_only_what_was_typed_last() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    host.add_title("Anime", frieren());

    let answers = discord.typing(&Person::new("1", "ada"), "request", "title", &["fr", "fri", "frie"]).await?;
    let frieren = vec![("anilist:154587".to_string(), "Frieren (2023)".to_string())];
    assert_eq!(answers, [vec![], vec![], frieren.clone()]);

    // What was looked up already comes back at once, for anyone.
    let (ada, bea) = (Person::new("1", "ada"), Person::new("2", "bea"));
    assert_eq!(discord.autocomplete(&ada, "request", "title", "fri").await?, frieren);
    assert_eq!(discord.autocomplete(&bea, "request", "title", "frier").await?, frieren);
    Ok(())
}

#[tinysdk::test]
async fn asks_which_library_when_several_fit() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    let dune =
        Title { provider: Provider::Tmdb, id: "438631".into(), name: "Dune".into(), year: Some(2021), ..frieren() };
    host.add_title("Movies", dune);
    let ada = Person::new("1", "ada");
    linked(&host, &ada);

    // Typed without picking a suggestion.
    discord.command(&ada, "request", &[("title", json!("dune"))]).await?;
    assert_eq!(discord.last_reply().choices(), ["Movies", "Shows"]);
    discord.pick(&ada, "Movies").await?;

    assert_eq!(host.title_requests().pop().unwrap().1.library, "Movies");
    let reply = discord.last_reply();
    assert_eq!(
        (reply.method.as_str(), reply.text()),
        ("PATCH", "Asked for **Dune (2021)** in Movies. You'll hear when it's approved.".into())
    );
    Ok(())
}

#[tinysdk::test]
async fn requests_within_their_permissions() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    host.add_title("Anime", frieren());
    let ada = Person::new("1", "ada");
    let user = linked(&host, &ada);
    host.set_permission(user, "request", false);

    discord.command(&ada, "request", &[("title", json!("Frieren"))]).await?;
    assert_eq!(discord.last_reply().text(), "You don't have access to this.");
    assert!(host.title_requests().is_empty());

    discord.command(&ada, "request", &[("title", json!("anilist:1"))]).await?;
    assert_eq!(discord.last_reply().text(), "Pick the title from the suggestions again.");
    Ok(())
}

fn request(id: i64, user: User) -> Request {
    Request {
        id,
        user,
        library: Some(Library::new("Anime")),
        title_id: "154587".into(),
        name: "Frieren".into(),
        year: Some(2023),
        poster: None,
        note: Some("please".into()),
    }
}

#[tinysdk::test]
async fn approves_for_people_who_manage_requests() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    let asker = host.add_user("cid", false);
    let id = host.add_request();

    host.emit(Event::RequestCreated(request(id, asker))).await?;
    let posted = discord.posted("30").pop().unwrap();
    assert_eq!(posted.text(), "Frieren (2023)\nAsked by: cid\nLibrary: Anime\nNote: please\nWaiting for a decision");
    assert_eq!(posted.buttons(), [format!("approve:{id}"), format!("decline:{id}")]);

    let (ada, bea) = (Person::new("1", "ada"), Person::new("2", "bea"));
    discord.press(&ada, &format!("approve:{id}")).await?;
    assert_eq!(discord.last_reply().text(), "Link your account first, with `/link`.");

    linked(&host, &ada);
    discord.press(&ada, &format!("approve:{id}")).await?;
    let reply = discord.last_reply();
    assert_eq!(reply.text(), "Only people who can manage requests on tinystream can approve or decline them.");
    assert!(reply.private());
    assert_eq!(host.request_state(id), Some(RequestState::Pending));

    let manager = linked(&host, &bea);
    host.set_permission(manager, "manageRequests", true);
    discord.press(&bea, &format!("approve:{id}")).await?;
    assert_eq!(host.request_state(id), Some(RequestState::Approved));
    let update = discord.last_reply();
    assert_eq!(update.method, "PATCH");
    assert!(update.text().ends_with("Approved by bea"), "{}", update.text());
    assert!(update.buttons().is_empty());

    // tinystream says it was approved, and the message keeps who did it.
    host.emit(Event::RequestApproved(request(id, asker))).await?;
    let edited = discord.posted("30").pop().unwrap();
    assert_eq!((edited.method.as_str(), edited.path.as_str()), ("PATCH", "/channels/30/messages/1000"));
    assert!(edited.text().ends_with("Approved by bea"));
    Ok(())
}

#[tinysdk::test]
async fn decides_only_in_the_server() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    let id = host.add_request();
    let bea = Person::new("2", "bea");
    let manager = linked(&host, &bea);
    host.set_permission(manager, "manageRequests", true);

    discord.set_guild(None);
    discord.press(&bea, &format!("decline:{id}")).await?;
    assert_eq!(discord.last_reply().text(), "Requests can only be decided in the server they were posted in.");
    assert_eq!(host.request_state(id), Some(RequestState::Pending));
    Ok(())
}

#[tinysdk::test]
async fn posts_requests_decided_already_without_buttons() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    let asker = host.add_user("cid", true);
    let id = host.add_request();
    tinysdk::User::from_id(asker.id()).approve(id).await?;

    host.emit(Event::RequestCreated(request(id, asker))).await?;
    let posted = discord.posted("30").pop().unwrap();
    assert!(posted.buttons().is_empty());
    assert!(posted.text().ends_with("Approved"));

    // Decisions made in tinystream, about requests it never posted, are posted.
    let other = host.add_request();
    host.emit(Event::RequestDeclined(request(other, asker))).await?;
    assert!(discord.posted("30").pop().unwrap().text().ends_with("Declined"));
    Ok(())
}

#[tinysdk::test]
async fn invites_within_their_permissions() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    let ada = Person::new("1", "ada");
    let user = linked(&host, &ada);

    let suggestions = discord.autocomplete(&ada, "invite", "library", "ani").await?;
    assert_eq!(suggestions, [("Anime".to_string(), "Anime".to_string())]);
    discord.command(&ada, "invite", &[("uses", json!(2)), ("days", json!(3)), ("library", json!("Anime"))]).await?;
    let (who, invite) = host.invites().pop().unwrap();
    assert_eq!((who, invite.max_uses, invite.hours), (user, 2, 72));
    assert_eq!(invite.scope, Some(json!({ "libraries": ["Anime"] })));
    let reply = discord.last_reply();
    assert!(reply.text().contains("https://tinystream.test/invite#test-1"), "{}", reply.text());
    assert!(reply.text().starts_with("Here's your invite, to see only Anime."));

    host.set_permission(user, "invite", false);
    discord.command(&ada, "invite", &[]).await?;
    assert_eq!(discord.last_reply().text(), "You don't have access to this.");
    assert_eq!(host.invites().len(), 1);
    Ok(())
}

#[tinysdk::test]
async fn links_expire_after_ten_minutes() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    let ada = Person::new("1", "ada");
    let user = host.add_user("ada.tiny", false);

    discord.command(&ada, "link", &[]).await?;
    let reply = discord.last_reply();
    assert!(reply.private());
    let stale = reply.buttons().pop().unwrap();
    discord.advance(Duration::from_secs(10 * 60)).await?;
    assert!(!host.open_link(&stale, user));

    discord.command(&ada, "link", &[]).await?;
    let fresh = discord.last_reply().buttons().pop().unwrap();
    assert!(host.open_link(&fresh, user));
    assert_eq!(accounts::user_of("1").await?, Some(user));

    discord.command(&ada, "unlink", &[]).await?;
    assert_eq!(accounts::user_of("1").await?, None);
    assert_eq!(host.views_changed(), [Some(user)]);
    discord.command(&ada, "unlink", &[]).await?;
    assert_eq!(discord.last_reply().text(), "Your Discord account isn't linked to tinystream.");
    Ok(())
}

#[tinysdk::test]
async fn lists_servers_and_channels_once_running() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let form = host.settings_form().await;
    let kinds: Vec<&Kind> = form.iter().map(|f| &f.kind).collect();
    assert_eq!(kinds, [&Kind::Secret, &Kind::Text, &Kind::LibraryMap(Each::Text), &Kind::Text]);

    let _discord = running(&host).await?;
    host.on("GET", "https://discord.com/api/v10/users/@me/guilds").json(&json!([{ "id": "10", "name": "Home" }]));
    host.on("GET", "https://discord.com/api/v10/guilds/10/channels").json(&json!([
        { "id": "21", "name": "news", "type": 0, "position": 2 },
        { "id": "20", "name": "anime", "type": 0, "position": 1 },
        { "id": "22", "name": "Voice", "type": 2, "position": 0 },
    ]));
    let channels = vec![FormChoice::new("20", "#anime"), FormChoice::new("21", "#news")];
    let form = host.settings_form().await;
    assert_eq!(form[1].kind, Kind::Select(vec![FormChoice::new("10", "Home")]));
    assert_eq!(form[2].kind, Kind::LibraryMap(Each::Select(channels.clone())));
    assert_eq!(form[3].kind, Kind::Select(channels));
    Ok(())
}

#[tinysdk::test]
async fn sends_notifications_as_direct_messages() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let discord = running(&host).await?;
    let ada = Person::new("1", "ada");
    let user = linked(&host, &ada);

    let mut notification = Notification::new(user, "Frieren S01E05 aired");
    notification.link = Some("https://tinystream.test/title/1".into());
    host.notify((), notification).await?;
    let sent = discord.sent();
    let opened = sent.iter().find(|s| s.path == "/users/@me/channels").unwrap();
    assert_eq!(opened.body, json!({ "recipient_id": "1" }));
    let message = discord.posted("900").pop().unwrap();
    assert_eq!(message.text(), "Frieren S01E05 aired");
    assert_eq!(message.body["embeds"][0]["url"], "https://tinystream.test/title/1");

    // People without a linked account get nothing.
    let before = discord.sent().len();
    host.notify((), Notification::new(host.add_user("bea", false), "Hi")).await?;
    assert_eq!(discord.sent().len(), before);
    Ok(())
}

#[tinysdk::test]
async fn shows_the_link_in_peoples_settings() -> Result<()> {
    let host = TestHost::<Discord>::new();
    let _discord = running(&host).await?;
    let user = host.add_user("ada.tiny", false);

    assert!(host.view(user).await?.shows("Use /link in Discord"));
    host.link(Identity::new("1", "ada"), user);
    let view = host.view(user).await?;
    assert!(view.shows("ada"));
    let unlink = view.button("Unlink").unwrap();
    assert!(matches!(unlink, Act::Unlink));

    host.act(user, Act::Unlink, Default::default()).await?;
    assert!(host.links().is_empty());
    Ok(())
}
