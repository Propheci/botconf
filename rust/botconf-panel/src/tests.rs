//! The panel driven as a front end would: render, press a button's token,
//! answer a question.

use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};

use botconf::{DynamicSection, Kind, RuntimeSetting};
use serde_json::{Value, json};

use crate::{
    Action, ActionCall, Ask, AskKind, Input, Limits, Page, Panel, PanelError, PreviewCall,
    Question, Reaction, Screen, SectionAction, SettingQuestion, Target,
    testing::{FLAVOURS, FakeNames, LIMITS, Toy, panel, viewer},
    tokens::{HANDLE_LEN, MemoryTokenStore},
};

fn target(panel: &Panel<Toy>, key: &str) -> Target {
    let catalog = panel.store().catalog();
    let position = catalog
        .live()
        .find(|(_, entry)| entry.key == key)
        .unwrap()
        .0;
    Target::setting(position)
}

/// The buttons of a screen, as (label, token).
fn buttons(screen: &Screen) -> Vec<(String, String)> {
    screen
        .rows
        .iter()
        .flatten()
        .map(|button| (button.label.clone(), button.token.clone()))
        .collect()
}

fn labels(screen: &Screen) -> Vec<String> {
    buttons(screen)
        .into_iter()
        .map(|(label, _)| label)
        .collect()
}

/// The token of the first button whose label contains `label`.
fn find(screen: &Screen, label: &str) -> String {
    buttons(screen)
        .into_iter()
        .find(|(text, _)| text.contains(label))
        .unwrap_or_else(|| panic!("no {label:?} in {:?}", labels(screen)))
        .1
}

/// The action of a stateless token.
fn action(token: &str) -> Action {
    Action::parse(token).unwrap_or_else(|| panic!("{token} is not stateless"))
}

async fn render(panel: &Panel<Toy>, page: &Page) -> Screen {
    panel.render(page, &viewer(&FakeNames, &LIMITS)).await
}

async fn press(panel: &Panel<Toy>, token: &str) -> Reaction<Toy> {
    panel
        .press(token, &viewer(&FakeNames, &LIMITS))
        .await
        .unwrap()
}

/// Presses `token` and returns the redrawn screen.
async fn press_screen(panel: &Panel<Toy>, token: &str) -> Screen {
    press(panel, token).await.screen.expect("a screen")
}

fn value(panel: &Panel<Toy>, key: &str) -> Option<Value> {
    panel.store().current().value(key)
}

fn text(screen: &Screen) -> String {
    screen.text.to_plain()
}

/// Answers the panel's `ask` question about `key` with `input`.
async fn answer(
    panel: &Panel<Toy>,
    target: Target,
    ask: AskKind,
    input: Input,
) -> Result<Reaction<Toy>, PanelError> {
    let question = Question::new(target, ask);
    panel
        .answer(&question, input, &viewer(&FakeNames, &LIMITS))
        .await
}

fn typed(text: &str) -> Input {
    Input::Text(text.into())
}

#[tokio::test]
async fn the_home_screen_lists_the_settings_and_sections() {
    let panel = panel().await;
    let home = render(&panel, &Page::Home).await;
    let labels = labels(&home);

    for label in [
        "Features: 2 of 2 on",
        "Admins: none",
        "Greeting: not set",
        "Level: info",
        "Lamp ›",
    ] {
        assert!(labels.contains(&label.to_string()), "{label}: {labels:?}");
    }
    assert_eq!(
        action(&find(&home, "Lamp")),
        Action::open(Page::Section("lamp".into()))
    );

    // Sections get the host's note.
    panel
        .store()
        .set("disabled", json!(["lamp"]), None)
        .await
        .unwrap();
    let home = render(&panel, &Page::Home).await;
    find(&home, "Lamp (off) ›");
    let lamp = render(&panel, &Page::Section("lamp".into())).await;
    assert!(text(&lamp).contains("Note: off."), "{}", text(&lamp));
}

#[tokio::test]
async fn home_lists_settings_and_sections() {
    let panel = panel().await;
    let home = render(&panel, &Page::Home).await;
    let spans = &home.text.0;
    assert_eq!(spans[0].text, "⚙️ ");
    assert_eq!(spans[1], crate::Span::bold("Settings"));
    assert!(spans[2].text.starts_with("\nTap a setting to change it."));

    // The settings, then the sections, then Reload and Close.
    let rows: Vec<Vec<_>> = home
        .rows
        .iter()
        .map(|row| row.iter().map(|button| button.label.clone()).collect())
        .collect();
    assert_eq!(rows[0], ["Features: 2 of 2 on"]);
    assert_eq!(rows[rows.len() - 2], ["Lamp ›"]);
    assert_eq!(rows[rows.len() - 1], ["🔄 Reload", "✖️ Close"]);
}

#[tokio::test]
async fn dynamic_sections_are_listed_after_the_schemas() {
    let panel = panel().await;
    let section = DynamicSection {
        id: "connector:tg-1".into(),
        path: "connectors.tg-1".into(),
        title: "Telegram".into(),
        description: "The Telegram connector".into(),
        settings: vec![RuntimeSetting::owned(
            "mode",
            "How edits show",
            Kind::text(false),
        )],
        validator: Arc::new(|value: &Value| Ok(value.clone())),
        base: json!({ "mode": "in_place" }),
        base_source: "connector tg-1".into(),
    };
    panel.store().register_section(section).await.unwrap();
    let home = render(&panel, &Page::Home).await;
    let rows = labels(&home);
    let lamp = rows.iter().position(|label| label == "Lamp ›").unwrap();
    let telegram = rows.iter().position(|label| label == "Telegram ›").unwrap();
    assert!(lamp < telegram, "{rows:?}");

    let page = press_screen(&panel, &find(&home, "Telegram")).await;
    assert!(
        text(&page).contains("The Telegram connector"),
        "{}",
        text(&page)
    );
    find(&page, "Mode: in_place");
}

#[tokio::test]
async fn toggles_turn_features_on_and_off() {
    let panel = panel().await;
    let features = Page::Setting(target(&panel, "disabled"));
    let screen = render(&panel, &features).await;

    let screen = press_screen(&panel, &find(&screen, "✅ Lamp")).await;
    assert_eq!(value(&panel, "disabled"), Some(json!(["lamp"])));
    assert!(text(&screen).starts_with("✅ Saved"), "{}", text(&screen));
    assert!(
        text(&screen).contains("changed from Telegram"),
        "{}",
        text(&screen)
    );

    let screen = press_screen(&panel, &find(&screen, "⬜ Lamp")).await;
    assert_eq!(value(&panel, "disabled"), Some(json!([])));

    // Back to the file's value.
    press(&panel, &find(&screen, "config file's value")).await;
    assert!(panel.store().current().overrides().is_empty());
}

#[tokio::test]
async fn choices_are_picked() {
    let panel = panel().await;
    let level = Page::Setting(target(&panel, "level"));
    let screen = render(&panel, &level).await;

    let screen = press_screen(&panel, &find(&screen, "debug (verbose)")).await;
    assert_eq!(panel.store().current().config.level, "debug");
    assert!(
        labels(&screen)
            .iter()
            .any(|label| label == "🔘 debug (verbose)")
    );
    assert_eq!(
        action(&find(&screen, "Other")),
        Action::Ask(target(&panel, "level"), AskKind::Value)
    );
}

#[tokio::test]
async fn map_entries_are_added_from_their_names_and_deleted() {
    let panel = panel().await;
    let access = target(&panel, "access");
    let screen = render(&panel, &Page::Setting(access.clone())).await;

    // A new entry, opened right away.
    let screen = press_screen(&panel, &find(&screen, "➕ Lamp")).await;
    assert_eq!(value(&panel, "access.lamp"), Some(json!([])));
    assert!(text(&screen).contains("Access › lamp"), "{}", text(&screen));
    assert_eq!(
        action(&find(&screen, "➕ Add")),
        Action::Ask(access.entry("lamp"), AskKind::Items)
    );

    panel
        .store()
        .extend("access.lamp", vec![json!(5)], None)
        .await
        .unwrap();
    let screen = render(&panel, &Page::Setting(access.entry("lamp"))).await;
    assert_eq!(
        action(&find(&screen, "❌ 5")),
        Action::Remove(access.entry("lamp"), json!(5))
    );

    let screen = press_screen(&panel, &find(&screen, "Delete entry")).await;
    assert!(panel.store().current().config.access.is_empty());
    assert!(
        text(&screen).contains("No entries yet"),
        "{}",
        text(&screen)
    );
}

#[tokio::test]
async fn known_users_and_chats_are_shown_by_name() {
    let panel = panel().await;
    for (key, value) in [("admins", json!([7, 8])), ("alerts_chat", json!(-100))] {
        panel.store().set(key, value, None).await.unwrap();
    }

    let admins = render(&panel, &Page::Setting(target(&panel, "admins"))).await;
    assert!(text(&admins).contains("Ann (@ann)"), "{}", text(&admins));
    assert_eq!(
        action(&find(&admins, "❌ Ann")),
        Action::Remove(target(&panel, "admins"), json!(7))
    );
    find(&admins, "❌ 8");

    let alerts = render(&panel, &Page::Setting(target(&panel, "alerts_chat"))).await;
    assert!(text(&alerts).contains("Now: Family"), "{}", text(&alerts));
}

#[tokio::test]
async fn references_of_unknown_domains_are_typed_and_listed() {
    let panel = panel().await;
    // A quoted id stays a string, even when it looks like a number.
    let things = target(&panel, "things");
    answer(
        &panel,
        things.clone(),
        AskKind::Items,
        typed("\"42\" a@b 42"),
    )
    .await
    .unwrap();
    assert_eq!(value(&panel, "things"), Some(json!(["42", "a@b", 42])));

    let screen = render(&panel, &Page::Setting(things.clone())).await;
    assert!(text(&screen).contains("a@b"), "{}", text(&screen));
    assert!(text(&screen).contains("42"), "{}", text(&screen));

    press(&panel, &find(&screen, "❌ a@b")).await;
    assert_eq!(value(&panel, "things"), Some(json!(["42", 42])));

    // ❌ removes the string, not the number that looks the same.
    let screen = render(&panel, &Page::Setting(things)).await;
    press(&panel, &find(&screen, "❌ 42")).await;
    assert_eq!(value(&panel, "things"), Some(json!([42])));
}

#[tokio::test]
async fn usernames_resolve_through_the_user_domain() {
    let panel = panel().await;
    answer(
        &panel,
        target(&panel, "admins"),
        AskKind::Items,
        typed("@ann"),
    )
    .await
    .unwrap();
    assert_eq!(value(&panel, "admins"), Some(json!([7])));
}

#[tokio::test]
async fn forms_are_edited_field_by_field() {
    let panel = panel().await;
    let presets = target(&panel, "features.lamp.presets");
    panel
        .store()
        .set(
            "features.lamp.presets.night",
            json!({ "brightness": 10, "white": "warm" }),
            None,
        )
        .await
        .unwrap();
    let night = presets.entry("night");
    let preset = |panel: &Panel<Toy>| value(panel, "features.lamp.presets.night");

    let screen = render(&panel, &Page::Setting(night.clone())).await;
    find(&screen, "Brightness: 10% ›");

    // A suggested number.
    let brightness = render(&panel, &Page::Setting(night.field(0))).await;
    press(&panel, &find(&brightness, "50%")).await;
    assert_eq!(
        preset(&panel),
        Some(json!({ "brightness": 50, "white": "warm" }))
    );

    // Fields of a group exclude each other.
    let colour = render(&panel, &Page::Setting(night.field(2))).await;
    assert!(text(&colour).contains("clears White"), "{}", text(&colour));
    press(&panel, &find(&colour, "red")).await;
    assert_eq!(
        preset(&panel),
        Some(json!({ "brightness": 50, "color": "red" }))
    );

    // Fields are cleared with 🚫 None.
    let colour = render(&panel, &Page::Setting(night.field(2))).await;
    press(&panel, &find(&colour, "None")).await;
    assert_eq!(preset(&panel), Some(json!({ "brightness": 50 })));
}

#[tokio::test]
async fn clearing_an_optional_text() {
    let panel = panel().await;
    let greeting = target(&panel, "greeting");
    panel
        .store()
        .set("greeting", json!("hi"), None)
        .await
        .unwrap();
    press(&panel, &Action::Clear(greeting).encode()).await;
    assert_eq!(panel.store().current().config.greeting, None);
}

#[tokio::test]
async fn reads_answers_by_kind() {
    let panel = panel().await;
    let edit = |reaction: Result<Reaction<Toy>, PanelError>| reaction.unwrap().change.is_some();

    let admins = target(&panel, "admins");
    assert!(edit(
        answer(&panel, admins.clone(), AskKind::Items, typed("12 @ann, 13")).await
    ));
    assert_eq!(value(&panel, "admins"), Some(json!([12, 7, 13])));
    let picked = Input::Picked {
        domain: crate::testing::USER.into(),
        ids: vec![json!(8), json!(9)],
    };
    assert!(edit(
        answer(&panel, admins.clone(), AskKind::Items, picked).await
    ));
    assert_eq!(value(&panel, "admins"), Some(json!([12, 7, 13, 8, 9])));
    assert!(matches!(
        answer(&panel, admins.clone(), AskKind::Items, typed("@bob")).await,
        Err(PanelError::Rejected(_))
    ));
    // A chat is not a user.
    let chat = Input::Picked {
        domain: crate::testing::CHAT.into(),
        ids: vec![json!(-100)],
    };
    assert!(
        answer(&panel, admins, AskKind::Items, chat.clone())
            .await
            .is_err()
    );

    let alerts = target(&panel, "alerts_chat");
    assert!(edit(
        answer(&panel, alerts.clone(), AskKind::Value, chat).await
    ));
    assert_eq!(value(&panel, "alerts_chat"), Some(json!(-100)));
    assert!(
        answer(&panel, alerts, AskKind::Value, typed("nope"))
            .await
            .is_err()
    );

    // Text is taken as typed, even when it looks like JSON.
    let greeting = target(&panel, "greeting");
    answer(&panel, greeting, AskKind::Value, typed(" true "))
        .await
        .unwrap();
    assert_eq!(value(&panel, "greeting"), Some(json!("true")));
}

#[tokio::test]
async fn reads_new_map_entries_and_form_fields() {
    let panel = panel().await;
    let presets = target(&panel, "features.lamp.presets");

    // A form's entries start from its initial value, and are opened.
    let reaction = answer(&panel, presets.clone(), AskKind::Entry, typed("cozy"))
        .await
        .unwrap();
    assert_eq!(
        value(&panel, "features.lamp.presets.cozy"),
        Some(json!({ "brightness": 100 }))
    );
    let screen = reaction.screen.unwrap();
    assert!(
        text(&screen).contains("Presets › cozy"),
        "{}",
        text(&screen)
    );

    for invalid in ["a.b", "a:b", "a#b", &"x".repeat(40)] {
        assert!(
            answer(&panel, presets.clone(), AskKind::Entry, typed(invalid))
                .await
                .is_err(),
            "{invalid}"
        );
    }

    // Other maps take the name, then the value.
    let notes = target(&panel, "features.lamp.notes");
    answer(
        &panel,
        notes.clone(),
        AskKind::Entry,
        typed("door \"shut\""),
    )
    .await
    .unwrap();
    assert_eq!(
        value(&panel, "features.lamp.notes.door"),
        Some(json!("shut"))
    );
    assert!(
        answer(&panel, notes, AskKind::Entry, typed("door"))
            .await
            .is_err()
    );

    // A number field, checked against its range.
    let brightness = presets.entry("cozy").field(0);
    panel
        .store()
        .set(
            "features.lamp.presets.cozy",
            json!({ "white": "warm" }),
            None,
        )
        .await
        .unwrap();
    answer(&panel, brightness.clone(), AskKind::Value, typed("40%"))
        .await
        .unwrap();
    assert_eq!(
        value(&panel, "features.lamp.presets.cozy"),
        Some(json!({ "brightness": 40, "white": "warm" }))
    );
    assert!(
        answer(&panel, brightness, AskKind::Value, typed("400"))
            .await
            .is_err()
    );
}

#[tokio::test]
async fn questions_name_the_setting_and_offer_pickers() {
    let panel = panel().await;
    let admins = target(&panel, "admins");
    let screen = render(&panel, &Page::Setting(admins.clone())).await;
    let reaction = press(&panel, &find(&screen, "➕ Add")).await;
    let ask = reaction.ask.unwrap();
    assert_eq!(ask.question, Question::new(admins, AskKind::Items));
    assert_eq!(
        ask.text.to_plain(),
        "Pick users with the buttons below, or send the ids or @usernames (of people who have \
         talked to me) to add to Admins."
    );
    assert_eq!(ask.picker.unwrap().domain, crate::testing::USER);
    assert_eq!(
        reaction.notice.as_deref(),
        Some("✏️ Waiting for your answer")
    );
    assert_eq!(Question::parse(&ask.question.encode()), Some(ask.question));
}

#[tokio::test]
async fn tokens_fit_the_limit() {
    let panel = panel().await;
    panel
        .store()
        .set("notes", json!({ "x".repeat(40): "long" }), None)
        .await
        .unwrap();
    let limits = Limits {
        token_bytes: 20,
        ..LIMITS
    };
    let view = viewer(&FakeNames, &limits);
    let catalog = panel.store().catalog();
    for (position, _) in catalog.live() {
        let page = Page::Setting(Target::setting(position));
        let wide = panel.render(&page, &viewer(&FakeNames, &LIMITS)).await;
        let narrow = panel.render(&page, &view).await;
        assert_eq!(labels(&wide), labels(&narrow), "{page:?}");
        for (_, token) in buttons(&narrow) {
            assert!(token.len() <= 20, "{token}");
        }
    }
}

#[tokio::test]
async fn long_entry_names_get_buttons_through_handles() {
    let panel = panel().await;
    let name = "n".repeat(60);
    panel
        .store()
        .set("notes", json!({ &name: "long" }), None)
        .await
        .unwrap();
    let notes = target(&panel, "notes");
    let screen = render(&panel, &Page::Setting(notes.clone())).await;
    let token = find(&screen, &name[..20]);
    assert!(
        token.starts_with('~') && token.len() == HANDLE_LEN,
        "{token}"
    );

    let opened = press_screen(&panel, &token).await;
    assert!(
        text(&opened).contains(&format!("Notes › {name}")),
        "{}",
        text(&opened)
    );
}

#[tokio::test]
async fn short_tokens_are_unchanged() {
    let panel = panel().await;
    let home = render(&panel, &Page::Home).await;
    assert_eq!(find(&home, "Features"), "o:s:0");
    assert_eq!(find(&home, "Lamp"), "o:m:lamp");
    assert_eq!(find(&home, "Reload"), "R");
    assert_eq!(find(&home, "Close"), "x");

    let features = render(&panel, &Page::Setting(target(&panel, "disabled"))).await;
    assert_eq!(find(&features, "Lamp"), "t:0:0");
    assert_eq!(find(&features, "Fan"), "t:0:1");
    assert_eq!(find(&features, "Back"), "o:h");

    let level = render(&panel, &Page::Setting(target(&panel, "level"))).await;
    assert_eq!(find(&level, "debug"), "p:3:1");
    assert_eq!(find(&level, "Other"), "a:3:v");

    panel.store().set("admins", json!([7]), None).await.unwrap();
    let admins = render(&panel, &Page::Setting(target(&panel, "admins"))).await;
    assert_eq!(find(&admins, "❌ Ann"), "r:2:7");
}

#[tokio::test]
async fn dynamic_picks_bind_the_value() {
    let panel = panel().await;
    *FLAVOURS.lock().unwrap() = vec!["a", "b", "c"];
    let flavour = Page::Setting(target(&panel, "flavour"));
    let screen = render(&panel, &flavour).await;
    let b = find(&screen, "⚪ b");

    // The list changes behind the drawn buttons.
    *FLAVOURS.lock().unwrap() = vec!["c", "b"];
    press(&panel, &b).await;
    assert_eq!(value(&panel, "flavour"), Some(json!("b")));

    // A value that is no longer offered: the list is redrawn.
    let a = find(&screen, "⚪ a");
    let stale = panel.press(&a, &viewer(&FakeNames, &LIMITS)).await;
    assert!(
        matches!(&stale, Err(PanelError::Stale { notice, .. }) if notice == "This list changed"),
        "{stale:?}"
    );
    assert_eq!(value(&panel, "flavour"), Some(json!("b")));
}

#[tokio::test]
async fn removing_an_item_removes_that_value() {
    let panel = panel().await;
    panel
        .store()
        .set("admins", json!([5, 6, 7]), None)
        .await
        .unwrap();
    let admins = target(&panel, "admins");
    let screen = render(&panel, &Page::Setting(admins)).await;
    let six = find(&screen, "❌ 6");

    // Another item goes first, moving 6.
    panel
        .store()
        .remove("admins", json!(5), None)
        .await
        .unwrap();
    press(&panel, &six).await;
    assert_eq!(value(&panel, "admins"), Some(json!([7])));

    let again = panel.press(&six, &viewer(&FakeNames, &LIMITS)).await;
    match again {
        Err(PanelError::Stale { notice, screen }) => {
            assert_eq!(notice, "This list changed");
            assert!(text(&screen).contains("Admins"), "{}", text(&screen));
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(value(&panel, "admins"), Some(json!([7])));
}

#[tokio::test]
async fn expired_handles_are_stale() {
    let now = Arc::new(AtomicI64::new(0));
    let clock = Arc::clone(&now);
    let panel = panel()
        .await
        .token_store(MemoryTokenStore::new())
        .token_ttl(std::time::Duration::from_secs(60))
        .clock(move || clock.load(Ordering::Relaxed));
    let name = "e".repeat(60);
    panel
        .store()
        .set("notes", json!({ &name: "long" }), None)
        .await
        .unwrap();
    let screen = render(&panel, &Page::Setting(target(&panel, "notes"))).await;
    let token = find(&screen, &name[..20]);

    now.store(2 * 60 * 1000, Ordering::Relaxed);
    for token in [token.as_str(), "~0000000000"] {
        match panel.press(token, &viewer(&FakeNames, &LIMITS)).await {
            Err(PanelError::Stale { notice, screen }) => {
                assert_eq!(notice, "This panel is out of date");
                assert!(text(&screen).contains("Settings"), "{}", text(&screen));
            }
            other => panic!("{other:?}"),
        }
    }
}

#[tokio::test]
async fn screens_are_paged_when_rows_are_limited() {
    let panel = panel().await;
    let limits = Limits {
        max_rows: Some(5),
        max_per_row: 5,
        ..LIMITS
    };
    let view = viewer(&FakeNames, &limits);
    // The top-level settings make more rows than fit.
    let first = panel.render(&Page::Home, &view).await;
    assert_eq!(first.rows.len(), 5);
    let nav = first.rows.last().unwrap();
    let nav_labels: Vec<_> = nav.iter().map(|button| button.label.as_str()).collect();
    assert_eq!(nav_labels, ["🔄 Reload", "✖️ Close", "▶"]);

    let next = nav.last().unwrap().token.clone();
    let second = panel.press(&next, &view).await.unwrap().screen.unwrap();
    let nav = second.rows.last().unwrap();
    assert_eq!(nav[0].label, "◀");
    let all: Vec<_> = [&first, &second]
        .iter()
        .flat_map(|screen| labels(screen))
        .collect();
    assert!(
        all.iter().any(|label| label.starts_with("Features")),
        "{all:?}"
    );
    assert!(
        all.iter().any(|label| label.starts_with("Admins")),
        "{all:?}"
    );

    // Without a limit, one screen holds everything.
    let whole = render(&panel, &Page::Home).await;
    assert!(whole.rows.len() > 5);
}

#[tokio::test]
async fn ref_items_offer_candidates() {
    let panel = panel().await;
    panel
        .store()
        .set("rooms", json!(["r1"]), None)
        .await
        .unwrap();
    let rooms = target(&panel, "rooms");
    let screen = render(&panel, &Page::Setting(rooms.clone())).await;
    let ask = press(&panel, &find(&screen, "➕ Add")).await.ask.unwrap();
    // Kitchen (r1) is listed already: ✅, and pressing it removes it.
    assert_eq!(
        ask_labels(&ask)[..4],
        ["✅ Kitchen", "➕ Garden", "➕ Garage", "➕ Hall 01"]
    );
    assert!(
        ask.text
            .to_plain()
            .contains("send part of a name to search"),
        "{}",
        ask.text.to_plain()
    );

    press(&panel, &ask_find(&ask, "➕ Garden")).await;
    assert_eq!(value(&panel, "rooms"), Some(json!(["r1", "r2"])));
    press(&panel, &ask_find(&ask, "✅ Kitchen")).await;
    assert_eq!(value(&panel, "rooms"), Some(json!(["r2"])));

    // A typed name that matches one candidate adds it.
    answer(&panel, rooms.clone(), AskKind::Items, typed("garage"))
        .await
        .unwrap();
    assert_eq!(value(&panel, "rooms"), Some(json!(["r2", "r3"])));

    // One that matches several asks again with those, to pick from.
    let search = answer(&panel, rooms.clone(), AskKind::Items, typed("ga"))
        .await
        .unwrap()
        .ask
        .unwrap();
    assert_eq!(ask_labels(&search), ["✅ Garden", "✅ Garage"]);
    assert!(
        search.text.to_plain().starts_with("Items matching “ga”:"),
        "{}",
        search.text.to_plain()
    );
    assert_eq!(value(&panel, "rooms"), Some(json!(["r2", "r3"])));

    // One that matches nothing, in a domain the front end does not know, is
    // taken as typed.
    answer(&panel, rooms, AskKind::Items, typed("attic"))
        .await
        .unwrap();
    assert_eq!(value(&panel, "rooms"), Some(json!(["r2", "r3", "attic"])));
}

#[tokio::test]
async fn ref_candidates_page_through_all() {
    let panel = panel().await;
    let rooms = target(&panel, "rooms");
    let screen = render(&panel, &Page::Setting(rooms)).await;
    let first = press(&panel, &find(&screen, "➕ Add")).await.ask.unwrap();
    let nav = |ask: &Ask| {
        ask.rows
            .last()
            .unwrap()
            .iter()
            .map(|b| b.label.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(first.rows.len(), 9, "8 rooms, then ▶");
    assert_eq!(nav(&first), ["▶"]);

    let second = press(&panel, &ask_find(&first, "▶")).await.ask.unwrap();
    assert_eq!(second.rows.len(), 9);
    assert_eq!(nav(&second), ["◀", "▶"]);
    let third = press(&panel, &ask_find(&second, "▶")).await.ask.unwrap();
    assert_eq!(third.rows.len(), 5, "the last 4 rooms, then ◀");
    assert_eq!(nav(&third), ["◀"]);
    let back = press(&panel, &ask_find(&third, "◀")).await.ask.unwrap();
    assert_eq!(ask_labels(&back), ask_labels(&second));

    let mut all: Vec<_> = [&first, &second, &third]
        .into_iter()
        .flat_map(ask_labels)
        .filter(|label| label.starts_with('➕'))
        .collect();
    all.dedup();
    assert_eq!(all.len(), 20, "{all:?}");

    // Fewer rows on the front end: smaller pages.
    let limits = Limits {
        max_rows: Some(5),
        ..LIMITS
    };
    let small = panel
        .press(&find(&screen, "➕ Add"), &viewer(&FakeNames, &limits))
        .await
        .unwrap()
        .ask
        .unwrap();
    assert_eq!(small.rows.len(), 4, "3 rooms, then ▶");
}

#[tokio::test]
async fn a_typed_name_with_spaces_is_read_whole_then_searched() {
    let panel = panel().await;
    let rooms = target(&panel, "rooms");

    // "hall" and "17" alone are not one room each, but "hall 17" is.
    answer(&panel, rooms.clone(), AskKind::Items, typed("hall 17"))
        .await
        .unwrap();
    assert_eq!(value(&panel, "rooms"), Some(json!(["r20"])));

    // Several words that match several rooms: a search, whole.
    let search = answer(&panel, rooms.clone(), AskKind::Items, typed("hall 1"))
        .await
        .unwrap()
        .ask
        .unwrap();
    assert!(
        search
            .text
            .to_plain()
            .starts_with("Items matching “hall 1”:"),
        "{}",
        search.text.to_plain()
    );
    let labels = ask_labels(&search);
    assert_eq!(labels.len(), 8, "Hall 10 to Hall 17, no ▶: {labels:?}");
    assert_eq!(labels[0], "➕ Hall 10");
    assert_eq!(labels[7], "✅ Hall 17");

    // Pressing one adds it.
    let page = press(&panel, &ask_find(&search, "➕ Hall 12")).await;
    assert!(page.ask.is_none());
    assert_eq!(value(&panel, "rooms"), Some(json!(["r20", "r15"])));

    // Words that are each one room are added each.
    answer(&panel, rooms, AskKind::Items, typed("kitchen, garden"))
        .await
        .unwrap();
    assert_eq!(
        value(&panel, "rooms"),
        Some(json!(["r20", "r15", "r1", "r2"]))
    );
}

#[tokio::test]
async fn a_single_reference_is_picked_from_candidates() {
    let panel = panel().await;
    let alerts = target(&panel, "alerts_chat");
    let screen = render(&panel, &Page::Setting(alerts.clone())).await;
    let ask = press(&panel, &find(&screen, "Change")).await.ask.unwrap();
    assert_eq!(ask_labels(&ask), ["⚪ Family", "⚪ Friends", "⚪ Work"]);

    press(&panel, &ask_find(&ask, "Friends")).await;
    assert_eq!(value(&panel, "alerts_chat"), Some(json!(-101)));
    let again = press(&panel, &find(&screen, "Change")).await.ask.unwrap();
    assert_eq!(ask_labels(&again), ["⚪ Family", "🔘 Friends", "⚪ Work"]);

    // Several matches: pick from them; one: set; an id: set.
    let search = answer(&panel, alerts.clone(), AskKind::Value, typed("f"))
        .await
        .unwrap()
        .ask
        .unwrap();
    assert_eq!(ask_labels(&search), ["⚪ Family", "🔘 Friends"]);
    answer(&panel, alerts.clone(), AskKind::Value, typed("work"))
        .await
        .unwrap();
    assert_eq!(value(&panel, "alerts_chat"), Some(json!(-102)));
    answer(&panel, alerts, AskKind::Value, typed("-555"))
        .await
        .unwrap();
    assert_eq!(value(&panel, "alerts_chat"), Some(json!(-555)));
}

#[tokio::test]
async fn candidates_on_a_draft_change_the_draft() {
    let panel = panel().await;
    let routes = target(&panel, "routes");
    let draft = answer(&panel, routes, AskKind::Entry, typed("home"))
        .await
        .unwrap()
        .screen
        .unwrap();
    let field = press_screen(&panel, &find(&draft, "Room:")).await;
    let ask = press(&panel, &find(&field, "✏️ Change")).await.ask.unwrap();
    let next = press(&panel, &ask_find(&ask, "▶")).await.ask.unwrap();
    assert!(
        matches!(&next.question, Question::Setting(question) if question.draft.is_some()),
        "{:?}",
        next.question
    );
    let redrawn = press_screen(&panel, &ask_find(&next, "Hall 06")).await;
    assert!(
        labels(&redrawn).iter().any(|label| label == "Room: r9 ›"),
        "{:?}",
        labels(&redrawn)
    );
    // Nothing is stored until the draft is saved.
    assert!(
        value(&panel, "routes")
            .and_then(|routes| routes.get("home").cloned())
            .is_none()
    );

    // A search on a draft's question keeps the draft.
    let question = match next.question {
        Question::Setting(question) => question,
        Question::Data(_) => unreachable!(),
    };
    let search = panel
        .answer(
            &Question::Setting(question),
            typed("hall 0"),
            &viewer(&FakeNames, &LIMITS),
        )
        .await
        .unwrap()
        .ask
        .unwrap();
    assert!(
        matches!(&search.question, Question::Setting(question) if question.draft.is_some()),
        "{:?}",
        search.question
    );
    assert_eq!(ask_labels(&search).len(), 8);
}

/// The labels of a question's buttons, ◀ / ▶ included.
fn ask_labels(ask: &Ask) -> Vec<String> {
    ask.rows
        .iter()
        .flatten()
        .map(|button| button.label.clone())
        .filter(|label| label != "◀" && label != "▶")
        .collect()
}

/// The token of the question's button whose label contains `label`.
fn ask_find(ask: &Ask, label: &str) -> String {
    ask.rows
        .iter()
        .flatten()
        .find(|button| button.label.contains(label))
        .unwrap_or_else(|| panic!("no {label:?} in {:?}", ask.rows))
        .token
        .clone()
}

#[tokio::test]
async fn closing_and_posting() {
    let panel = panel().await;
    let closed = press(&panel, "x").await;
    assert!(closed.closed);
    assert_eq!(
        closed.screen.unwrap().text.to_plain(),
        "Settings closed; send /config to open them again."
    );

    let token = panel
        .post_token(&Page::Section("lamp".into()), &LIMITS)
        .unwrap();
    let posted = press(&panel, &token).await.post.unwrap();
    assert!(text(&posted).contains("The lamp"), "{}", text(&posted));

    assert!(matches!(
        panel.press("nonsense", &viewer(&FakeNames, &LIMITS)).await,
        Err(PanelError::Rejected(_))
    ));
}

/// Adds the route `name` from the routes' ➕ Add question: the draft it opens.
async fn new_route(panel: &Panel<Toy>, name: &str) -> Reaction<Toy> {
    let routes = target(panel, "routes");
    answer(panel, routes, AskKind::Entry, typed(name))
        .await
        .unwrap()
}

/// Opens the draft field `field` on `screen` and answers its question with
/// `text`: the redrawn draft.
async fn fill_in(panel: &Panel<Toy>, screen: &Screen, field: &str, text: &str) -> Screen {
    let page = press_screen(panel, &find(screen, &format!("{field}:"))).await;
    let ask = press(panel, &find(&page, "✏️ Change")).await.ask.unwrap();
    assert!(
        matches!(&ask.question, Question::Setting(question) if question.draft.is_some()),
        "{:?}",
        ask.question
    );
    panel
        .answer(&ask.question, typed(text), &viewer(&FakeNames, &LIMITS))
        .await
        .unwrap()
        .screen
        .unwrap()
}

#[tokio::test]
async fn a_new_entry_opens_a_draft() {
    let panel = panel().await;
    let reaction = new_route(&panel, "r1").await;
    assert_eq!(reaction.notice.as_deref(), Some(crate::press::FILL_IN));
    assert!(reaction.change.is_none());
    let draft = reaction.screen.unwrap();
    assert!(
        text(&draft).contains("draft, not saved"),
        "{}",
        text(&draft)
    );
    assert!(text(&draft).contains("X: ⚠️ needed"), "{}", text(&draft));
    // `y` only applies to a `b`.
    assert!(!text(&draft).contains("Y:"), "{}", text(&draft));
    assert!(!labels(&draft).iter().any(|label| label.contains("Save")));
    assert_eq!(value(&panel, "routes.r1"), None);

    let draft = fill_in(&panel, &draft, "X", "1").await;
    assert_eq!(value(&panel, "routes.r1"), None);
    let saved = press(&panel, &find(&draft, "💾 Save")).await;
    assert!(saved.change.is_some());
    assert_eq!(
        value(&panel, "routes.r1"),
        Some(json!({"kind": "a", "x": "1"}))
    );
    let entry = saved.screen.unwrap();
    assert!(!text(&entry).contains("draft"), "{}", text(&entry));
    assert!(text(&entry).contains("routes.r1"), "{}", text(&entry));
}

#[tokio::test]
async fn switching_a_kind_opens_a_draft() {
    let panel = panel().await;
    let stored = json!({"kind": "a", "x": "1"});
    panel
        .store()
        .set("routes.r2", stored.clone(), None)
        .await
        .unwrap();
    let entry = target(&panel, "routes").entry("r2");
    let page = render(&panel, &Page::Setting(entry)).await;
    // A stored `a` does not show `y`.
    assert!(!labels(&page).iter().any(|label| label.starts_with("Y:")));

    let kind = press_screen(&panel, &find(&page, "Kind:")).await;
    let reaction = press(&panel, &find(&kind, "⚪ B")).await;
    let notice = reaction.notice.unwrap();
    assert!(notice.starts_with("📝 Not saved yet"), "{notice}");
    assert!(notice.contains("route `r2`"), "{notice}");
    assert_eq!(value(&panel, "routes.r2"), Some(stored));
    let draft = reaction.screen.unwrap();
    // `x` was dropped with the switch; `y` is needed.
    assert!(text(&draft).contains("Y: ⚠️ needed"), "{}", text(&draft));
    assert!(!text(&draft).contains("X:"), "{}", text(&draft));

    let draft = fill_in(&panel, &draft, "Y", "2").await;
    press(&panel, &find(&draft, "💾 Save")).await;
    assert_eq!(
        value(&panel, "routes.r2"),
        Some(json!({"kind": "b", "y": "2"}))
    );
}

#[tokio::test]
async fn cancel_discards_the_draft() {
    let panel = panel().await;
    let draft = new_route(&panel, "r1").await.screen.unwrap();
    let draft = fill_in(&panel, &draft, "X", "1").await;
    let map = press_screen(&panel, &find(&draft, "✖️ Cancel")).await;
    assert!(text(&map).contains("No entries yet."), "{}", text(&map));
    assert_eq!(value(&panel, "routes.r1"), None);
    assert!(panel.store().current().overrides().is_empty());
}

#[tokio::test]
async fn an_invalid_save_is_refused() {
    let panel = panel().await;
    let entry = target(&panel, "routes").entry("r1");
    let token = Action::SaveDraft(entry, json!({"kind": "a"})).encode();
    match panel.press(&token, &viewer(&FakeNames, &LIMITS)).await {
        Err(PanelError::Rejected(reason)) => {
            assert!(reason.contains("route `r1`"), "{reason}");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(value(&panel, "routes.r1"), None);
}

#[tokio::test]
async fn a_typed_answer_edits_the_draft() {
    let panel = panel().await;
    let draft = new_route(&panel, "r1").await.screen.unwrap();
    let draft = fill_in(&panel, &draft, "X", "hello").await;
    assert!(text(&draft).contains("X: hello"), "{}", text(&draft));
    assert!(
        text(&draft).contains("draft, not saved"),
        "{}",
        text(&draft)
    );
    assert!(labels(&draft).iter().any(|label| label.contains("Save")));
    assert_eq!(value(&panel, "routes.r1"), None);
    assert!(panel.store().current().overrides().is_empty());
}

#[tokio::test]
async fn drafts_survive_a_new_panel() {
    let tokens = Arc::new(MemoryTokenStore::new());
    let first = panel().await.token_store(Arc::clone(&tokens));
    // As after a restart: another panel over the same settings and handles.
    let second = Panel::new(Arc::clone(first.store())).token_store(Arc::clone(&tokens));
    let limits = Limits {
        token_bytes: HANDLE_LEN,
        ..LIMITS
    };
    let view = viewer(&FakeNames, &limits);

    let routes = target(&first, "routes");
    let question = Question::new(routes, AskKind::Entry);
    let draft = first
        .answer(&question, typed("r1"), &view)
        .await
        .unwrap()
        .screen
        .unwrap();
    let token = find(&draft, "X:");
    assert!(token.starts_with('~'), "{token}");

    let field = second.press(&token, &view).await.unwrap().screen.unwrap();
    assert!(text(&field).contains("X"), "{}", text(&field));
    assert!(
        text(&field).contains("draft, not saved"),
        "{}",
        text(&field)
    );
    let back = second
        .press(&find(&field, "‹ Back"), &view)
        .await
        .unwrap()
        .screen
        .unwrap();
    // The same draft, without the notice it opened with.
    assert!(text(&draft).ends_with(&text(&back)), "{}", text(&back));
}

#[test]
fn old_questions_still_parse() {
    let lamp = Target::setting(3).entry("lamp");
    assert_eq!(
        Question::parse("i:3.lamp"),
        Some(Question::new(lamp, AskKind::Items))
    );
    // An entry name may hold a `|`.
    assert_eq!(
        Question::parse("v:3.a|b"),
        Some(Question::new(
            Target::setting(3).entry("a|b"),
            AskKind::Value
        ))
    );

    let drafted = Question::Setting(SettingQuestion {
        target: Target::setting(3).entry("r|1").field(1),
        ask: AskKind::Value,
        draft: Some(json!({"kind": "a|%7C", "x": "1:2"})),
    });
    assert_eq!(Question::parse(&drafted.encode()), Some(drafted));
}

#[tokio::test]
async fn questions_lead_back_to_the_page_that_asked() {
    let panel = panel().await;
    // A typed value, a picker and suggested references: each question has
    // ‹ Back to its setting.
    for key in ["greeting", "admins", "rooms"] {
        let setting = target(&panel, key);
        let page = render(&panel, &Page::Setting(setting.clone())).await;
        let ask_label = if key == "greeting" {
            "✏️ Change"
        } else {
            "➕ Add"
        };
        let ask = press(&panel, &find(&page, ask_label)).await.ask.unwrap();
        let back = ask.back.expect("every question has ‹ Back");
        assert_eq!(back.label, "‹ Back");
        assert_eq!(action(&back.token), Action::open(Page::Setting(setting)));
        let shown = press_screen(&panel, &back.token).await;
        assert_eq!(labels(&shown), labels(&page), "{key}");
    }
}

#[tokio::test]
async fn back_from_a_draft_question_keeps_the_draft() {
    let panel = panel().await;
    let draft = new_route(&panel, "r1").await.screen.unwrap();
    let draft = fill_in(&panel, &draft, "X", "1").await;
    // Ask for X again, then go back without answering.
    let field = press_screen(&panel, &find(&draft, "X:")).await;
    let ask = press(&panel, &find(&field, "✏️ Change")).await.ask.unwrap();
    let back = press_screen(&panel, &ask.back.unwrap().token).await;
    assert!(text(&back).contains("draft, not saved"), "{}", text(&back));
    assert!(text(&back).contains("X: 1"), "{}", text(&back));
    assert!(labels(&back).iter().any(|label| label == "💾 Save"));
    assert_eq!(value(&panel, "routes.r1"), None);
}

/// A panel whose `lamp` section offers `flash` (which works) and `fail`
/// (which does not) while `offered` holds, recording each call.
async fn panel_with_actions(
    offered: Arc<std::sync::atomic::AtomicBool>,
) -> (Panel<Toy>, Arc<std::sync::Mutex<Vec<ActionCall>>>) {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = Arc::clone(&calls);
    let panel = panel()
        .await
        .section_actions(move |_, id| {
            if id != "lamp" || !offered.load(Ordering::SeqCst) {
                return Vec::new();
            }
            ["flash", "fail"]
                .into_iter()
                .map(|action| SectionAction {
                    id: action.into(),
                    title: format!("⚡ {action}"),
                })
                .collect()
        })
        .on_action(move |call| {
            recorded.lock().unwrap().push(call.clone());
            Box::pin(async move {
                match call.action.as_str() {
                    "flash" => Ok("Flashed".to_string()),
                    _ => Err("down".to_string()),
                }
            })
        });
    (panel, calls)
}

fn lamp() -> Page {
    Page::Section("lamp".into())
}

#[tokio::test]
async fn a_section_lists_its_actions() {
    let offered = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (panel, _) = panel_with_actions(offered).await;
    let screen = render(&panel, &lamp()).await;
    let shown = labels(&screen);
    let flash = shown.iter().position(|label| label == "⚡ flash").unwrap();
    assert_eq!(shown[flash + 1], "⚡ fail");
    // After the section's settings, before ‹ Back.
    assert!(flash > 0, "{shown:?}");
    assert_eq!(shown.last().map(String::as_str), Some("‹ Back"));
    assert_eq!(
        action(&find(&screen, "⚡ flash")),
        Action::Run("lamp".into(), "flash".into())
    );
    // Other pages offer none.
    let home = render(&panel, &Page::Home).await;
    assert!(!labels(&home).iter().any(|label| label.starts_with('⚡')));
}

#[tokio::test]
async fn pressing_an_action_runs_it() {
    let offered = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (panel, calls) = panel_with_actions(offered).await;
    let token = find(&render(&panel, &lamp()).await, "⚡ flash");
    let reaction = press(&panel, &token).await;
    assert_eq!(reaction.notice.as_deref(), Some("Flashed"));
    let screen = reaction.screen.expect("the section is redrawn");
    assert!(text(&screen).contains("Lamp"), "{}", text(&screen));
    assert_eq!(
        *calls.lock().unwrap(),
        [ActionCall {
            section: "lamp".into(),
            action: "flash".into(),
            actor: Some("1".into()),
        }]
    );
}

#[tokio::test]
async fn a_failed_action_says_so() {
    let offered = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (panel, _) = panel_with_actions(offered).await;
    let token = find(&render(&panel, &lamp()).await, "⚡ fail");
    let reaction = press(&panel, &token).await;
    assert_eq!(reaction.notice.as_deref(), Some("❌ down"));
    assert!(reaction.screen.is_some());
}

#[tokio::test]
async fn an_action_no_longer_offered_is_stale() {
    let offered = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let (panel, calls) = panel_with_actions(Arc::clone(&offered)).await;
    let token = find(&render(&panel, &lamp()).await, "⚡ flash");
    offered.store(false, Ordering::SeqCst);
    let error = panel
        .press(&token, &viewer(&FakeNames, &LIMITS))
        .await
        .unwrap_err();
    let PanelError::Stale { notice, screen } = error else {
        panic!("stale, not {error:?}");
    };
    assert_eq!(notice, "This action is no longer offered");
    assert!(!labels(&screen).iter().any(|label| label.starts_with('⚡')));
    assert!(calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn without_a_handler_an_action_is_rejected() {
    let panel = panel().await;
    let token = Action::Run("lamp".into(), "flash".into()).encode();
    let error = panel
        .press(&token, &viewer(&FakeNames, &LIMITS))
        .await
        .unwrap_err();
    assert!(matches!(error, PanelError::Rejected(_)), "{error:?}");
}

#[tokio::test]
async fn a_long_action_takes_a_stored_handle() {
    let long = "a".repeat(80);
    let panel = panel()
        .await
        .section_actions({
            let long = long.clone();
            move |_, _| {
                vec![SectionAction {
                    id: long.clone(),
                    title: "Long".into(),
                }]
            }
        })
        .on_action(|call| Box::pin(async move { Ok(format!("ran {}", call.action.len())) }));
    let token = find(&render(&panel, &lamp()).await, "Long");
    assert!(token.len() <= LIMITS.token_bytes, "{token}");
    assert_eq!(
        press(&panel, &token).await.notice.as_deref(),
        Some("ran 80")
    );
}

/// A panel whose host previews `greeting`, `alerts_chat` and the routes,
/// recording every call.
async fn previewing() -> (Panel<Toy>, Arc<std::sync::Mutex<Vec<PreviewCall>>>) {
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let panel = panel().await.preview({
        let calls = Arc::clone(&calls);
        move |call| {
            calls.lock().unwrap().push(call.clone());
            let previewed = ["greeting", "alerts_chat"].contains(&call.key.as_str())
                || call.key.starts_with("routes.");
            Box::pin(async move { previewed.then(|| format!("Would store {}", call.value)) })
        }
    });
    (panel, calls)
}

#[tokio::test]
async fn a_previewed_answer_is_stored_on_save_only() {
    let (panel, calls) = previewing().await;
    let greeting = target(&panel, "greeting");

    let shown = answer(&panel, greeting.clone(), AskKind::Value, typed("hello"))
        .await
        .unwrap();
    assert_eq!(shown.notice.as_deref(), Some(crate::press::PREVIEWED));
    assert!(shown.change.is_none());
    assert_eq!(value(&panel, "greeting"), Some(Value::Null));
    let preview = shown.screen.unwrap();
    let title = {
        let catalog = panel.store().catalog();
        catalog
            .live()
            .find(|(_, entry)| entry.key == "greeting")
            .unwrap()
            .1
            .title
            .clone()
    };
    assert_eq!(preview.text.0[0], crate::Span::bold(title));
    assert!(
        text(&preview).ends_with("Would store \"hello\""),
        "{}",
        text(&preview)
    );
    assert_eq!(labels(&preview), ["💾 Save", "✖️ Cancel"]);
    assert_eq!(
        calls.lock().unwrap().as_slice(),
        [PreviewCall {
            key: "greeting".into(),
            value: json!("hello"),
            actor: Some("1".into()),
        }]
    );

    // 💾 Save stores it as shown, without asking the host again.
    let saved = press(&panel, &find(&preview, "💾 Save")).await;
    assert!(saved.change.is_some());
    assert_eq!(saved.notice.as_deref(), Some("✅ Saved"));
    assert_eq!(value(&panel, "greeting"), Some(json!("hello")));
    assert_eq!(calls.lock().unwrap().len(), 1);

    // ✖️ Cancel leaves the stored value.
    let shown = answer(&panel, greeting, AskKind::Value, typed("bye"))
        .await
        .unwrap();
    let cancelled = press(&panel, &find(&shown.screen.unwrap(), "✖️ Cancel")).await;
    assert!(cancelled.change.is_none());
    assert_eq!(value(&panel, "greeting"), Some(json!("hello")));
}

#[tokio::test]
async fn a_change_the_host_does_not_describe_is_stored_at_once() {
    let (panel, calls) = previewing().await;
    let token = Action::Pick(target(&panel, "level"), 0).encode();
    let picked = press(&panel, &token).await;
    assert!(picked.change.is_some());
    assert_eq!(picked.notice.as_deref(), Some("✅ Saved"));
    assert!(value(&panel, "level").is_some());
    assert_eq!(calls.lock().unwrap()[0].key, "level");
}

#[tokio::test]
async fn a_refused_value_is_not_previewed() {
    let (panel, calls) = previewing().await;
    let token = Action::PickRef(target(&panel, "alerts_chat"), json!("not a chat")).encode();
    let error = panel
        .press(&token, &viewer(&FakeNames, &LIMITS))
        .await
        .unwrap_err();
    assert!(matches!(error, PanelError::Rejected(_)), "{error:?}");
    assert!(calls.lock().unwrap().is_empty());
    assert_eq!(value(&panel, "alerts_chat"), Some(Value::Null));
}

#[tokio::test]
async fn picks_and_saved_drafts_are_previewed_with_what_they_store() {
    let (panel, calls) = previewing().await;

    let token = Action::PickRef(target(&panel, "alerts_chat"), json!(-100)).encode();
    let preview = press_screen(&panel, &token).await;
    assert!(
        text(&preview).ends_with("Would store -100"),
        "{}",
        text(&preview)
    );
    assert_eq!(value(&panel, "alerts_chat"), Some(Value::Null));
    press(&panel, &find(&preview, "💾 Save")).await;
    assert_eq!(value(&panel, "alerts_chat"), Some(json!(-100)));

    // A draft's 💾 Save previews the whole entry at the entry's key.
    let draft = new_route(&panel, "r1").await.screen.unwrap();
    let draft = fill_in(&panel, &draft, "X", "1").await;
    let preview = press_screen(&panel, &find(&draft, "💾 Save")).await;
    assert_eq!(value(&panel, "routes.r1"), None);
    let call = calls.lock().unwrap().last().cloned().unwrap();
    assert_eq!(call.key, "routes.r1");
    assert_eq!(call.value, json!({"kind": "a", "x": "1"}));
    let saved = press(&panel, &find(&preview, "💾 Save")).await;
    assert!(saved.change.is_some());
    assert_eq!(
        value(&panel, "routes.r1"),
        Some(json!({"kind": "a", "x": "1"}))
    );
}
