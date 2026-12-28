use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::process::Command;

use image::RgbaImage;

fn preview(arguments: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_mimir-desktop"))
        .arg("preview")
        .args(arguments)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn render(directory: &Path, scene: &str) -> RgbaImage {
    let target = directory.join(format!("{scene}.png"));
    preview(&[
        "--snap",
        target.to_str().unwrap(),
        "--scene",
        scene,
        "--size",
        "1100x720",
        "--scale",
        "1",
    ]);
    image::open(&target).unwrap().to_rgba8()
}

fn luminance(picture: &RgbaImage, x: u32, y: u32) -> u32 {
    picture.get_pixel(x, y).0[..3]
        .iter()
        .map(|channel| u32::from(*channel))
        .sum()
}

fn palette(picture: &RgbaImage) -> usize {
    picture
        .pixels()
        .map(|pixel| pixel.0)
        .collect::<HashSet<_>>()
        .len()
}

#[test]
fn preview_lists_every_screen_of_the_desktop_app() {
    let listed = preview(&["--list-scenes"]);
    let scenes: Vec<&str> = listed.lines().map(str::trim).collect();
    for scene in [
        "browse",
        "browse-light",
        "links",
        "links-light",
        "detail",
        "detail-light",
        "lightbox",
        "focus-note",
        "focus-code",
        "focus-portrait",
        "focus-file",
        "focus-link-thumb",
        "focus-failed",
        "palette",
        "search",
        "nothing",
        "filters",
        "menu",
        "menu-update",
        "menu-updating",
        "capture",
        "trash",
        "settings",
        "settings-light",
        "gardener",
        "profiles",
        "plugins",
        "plugin-form",
        "profile-form",
    ] {
        assert!(scenes.contains(&scene), "{scene} is missing from {listed}");
    }
}

#[test]
fn preview_renders_browse_detail_and_settings_in_both_appearances() {
    let directory = tempfile::tempdir().unwrap();
    let browse = render(directory.path(), "browse");
    let detail = render(directory.path(), "detail");
    let settings = render(directory.path(), "settings");
    let light = render(directory.path(), "browse-light");

    for picture in [&browse, &detail, &settings, &light] {
        assert_eq!(picture.dimensions(), (1100, 720));
        assert!(palette(picture) > 200, "the screen rendered almost blank");
    }
    assert_ne!(browse, detail);
    assert_ne!(browse, settings);
    assert!(luminance(&browse, 1097, 4) < 200);
    assert!(luminance(&light, 1097, 4) > 500);
}

#[test]
fn every_link_stays_recognizable_in_a_small_window() {
    let elements = play_at("links", &[], "860x560");
    for (id, expected) in [
        ("link-2", &["Contrast and colour in a dense interface"][..]),
        ("link-4", &["/protocols/ext-data-control-v1", "WAYLAND.APP"]),
        ("link-6", &["saaspo.com"]),
        ("link-9", &["FAILED", "Waiting for the compositor"]),
        ("link-11", &["PROCESSING", "/queue"]),
    ] {
        let visible: Vec<_> = elements
            .iter()
            .filter(|element| is_inside(element, &format!("card-{id}")))
            .filter_map(|element| element["text"].as_str())
            .collect();
        for text in expected {
            let count = visible.iter().filter(|shown| *shown == text).count();
            assert_eq!(count, 1, "{id}: {visible:?}");
        }
        assert!(
            !visible.iter().any(|shown| shown.contains("?view=full")),
            "{id}: {visible:?}"
        );
    }
}

fn play(scene: &str, events: &[&str]) -> Vec<serde_json::Value> {
    play_at(scene, events, "1100x720")
}

fn play_at(scene: &str, events: &[&str], size: &str) -> Vec<serde_json::Value> {
    let directory = tempfile::tempdir().unwrap();
    let tree = directory.path().join("tree.json");
    let script = directory.path().join("script.json");
    let timed: Vec<String> = (1_u32..)
        .zip(events)
        .map(|(step, event)| format!(r#"{{"t":{:.2},{event}}}"#, 0.12 * f64::from(step)))
        .collect();
    std::fs::write(&script, format!("[{}]", timed.join(","))).unwrap();
    preview(&[
        "--scene",
        scene,
        "--size",
        size,
        "--scale",
        "1",
        "--snap",
        directory.path().join("last.png").to_str().unwrap(),
        "--tree",
        tree.to_str().unwrap(),
        "--script",
        script.to_str().unwrap(),
        "--frames",
        &(60 + 8 * events.len()).max(90).to_string(),
    ]);
    let tree: serde_json::Value = serde_json::from_slice(&std::fs::read(tree).unwrap()).unwrap();
    tree["elements"].as_array().unwrap().clone()
}

fn is_inside(element: &serde_json::Value, key: &str) -> bool {
    element["path"]
        .as_str()
        .is_some_and(|path| path.split('/').any(|part| part == key))
}

fn shows(elements: &[serde_json::Value], key: &str) -> bool {
    elements.iter().any(|element| is_inside(element, key))
}

fn bounds(elements: &[serde_json::Value], key: &str) -> [f64; 4] {
    let element = elements
        .iter()
        .find(|element| {
            element["path"]
                .as_str()
                .unwrap()
                .ends_with(&format!("/{key}"))
        })
        .unwrap_or_else(|| panic!("{key} is not shown"));
    [0, 1, 2, 3].map(|side| element["rect"][side].as_f64().unwrap())
}

fn click(elements: &[serde_json::Value], key: &str) -> String {
    let [x, y, w, h] = bounds(elements, key);
    format!(r#""type":"click","x":{},"y":{}"#, x + w / 2.0, y + h / 2.0)
}

fn cards(elements: &[serde_json::Value]) -> Vec<(&str, &serde_json::Value)> {
    elements
        .iter()
        .filter_map(|element| Some((element["key"].as_str()?, &element["rect"])))
        .filter(|(key, _)| key.starts_with("card-"))
        .collect()
}

fn key(name: &str) -> String {
    format!(r#""type":"key","name":"{name}""#)
}

fn press(scene: &str, names: &[&str]) -> Vec<serde_json::Value> {
    let events: Vec<String> = names.iter().map(|name| key(name)).collect();
    let events: Vec<&str> = events.iter().map(String::as_str).collect();
    play(scene, &events)
}

#[test]
fn opened_item_steps_through_neighbors_and_returns_to_the_same_place_on_the_wall() {
    let after = |names: &[&str]| {
        let mut keys = vec!["Down"; 4];
        keys.extend_from_slice(names);
        press("browse", &keys)
    };
    let [still, wall, opened, forward, closed] = std::thread::scope(|scope| {
        [
            scope.spawn(|| press("browse", &[])),
            scope.spawn(|| after(&[])),
            scope.spawn(|| after(&["Enter"])),
            scope.spawn(|| after(&["Enter", "Right"])),
            scope.spawn(|| after(&["Enter", "Right", "Left", "Escape"])),
        ]
        .map(|run| run.join().unwrap())
    });

    assert_ne!(cards(&still), cards(&wall), "the arrows did not scroll");
    for focused in [&opened, &forward] {
        assert!(shows(focused, "focus-view") && !shows(focused, "top-bar"));
        for (in_wall, in_focus) in [
            ("search-open", "focus-back"),
            ("branch", "branch"),
            ("app-menu", "item-menu"),
        ] {
            assert_eq!(bounds(&wall, in_wall), bounds(focused, in_focus));
        }
    }
    assert_ne!(opened, forward);
    assert!(!shows(&closed, "focus-view"));
    assert_eq!(cards(&closed), cards(&wall));
}

#[test]
fn wheel_scrolls_the_wall_and_opening_a_card_keeps_its_place() {
    let wheel = r#""type":"wheel","x":600,"y":300,"dx":0,"dy":-160"#;
    let still = play("browse", &[]);
    let scrolled = play("browse", &[wheel]);
    let place = bounds(&scrolled, "card-objects");
    assert!((bounds(&still, "card-objects")[1] - place[1] - 160.0).abs() < 1.0);

    let (x, y) = (place[0] + place[2] / 2.0, place[1] + place[3] / 2.0);
    let click = format!(r#""type":"click","x":{x},"y":{y}"#);
    assert!(shows(&play("browse", &[wheel, &click]), "focus-view"));
    let escaped = play("browse", &[wheel, &click, &key("Escape")]);
    assert_eq!(cards(&escaped), cards(&scrolled));
}

#[test]
fn typing_or_slash_opens_search_in_place_of_the_branch_and_escape_restores_it() {
    let resting = press("browse", &[]);
    assert!(shows(&resting, "branch") && !shows(&resting, "search-box"));
    let typed = play("browse", &[r#""type":"type","text":"q""#]);
    for searching in [press("browse", &["/"]), typed] {
        assert!(shows(&searching, "search-box") && !shows(&searching, "branch"));
        assert_eq!(cards(&searching), cards(&resting));
    }
    let restored = press("browse", &["/", "Escape"]);
    assert!(shows(&restored, "branch") && !shows(&restored, "search-box"));
}

#[test]
fn search_and_notes_stay_reachable_from_focus_mode() {
    let searched = press("focus-note", &["/"]);
    assert!(shows(&searched, "search-box") && shows(&searched, "wall"));
    assert!(!shows(&searched, "focus-view"));

    let menu = play("focus-menu", &[]);
    assert!(!shows(&menu, "my-note"));
    let [x, y, w, h] = bounds(&menu, "item-note");
    let (x, y) = (x + w / 2.0, y + h / 2.0);
    let click = format!(r#""type":"click","x":{x},"y":{y}"#);
    let noted = play("focus-menu", &[&click]);
    assert!(shows(&noted, "my-note"));
    assert!(!shows(&noted, "item-note"));
}

#[test]
fn an_available_update_is_offered_in_the_more_menu() {
    let texts = |elements: &[serde_json::Value]| -> Vec<String> {
        elements
            .iter()
            .filter(|element| is_inside(element, "update"))
            .filter_map(|element| Some(element["text"].as_str()?.to_string()))
            .collect()
    };
    assert!(!shows(&play("menu", &[]), "update"));
    let offered = play("menu-update", &[]);
    assert_eq!(texts(&offered), ["Update to v0.4.0"]);
    assert_eq!(texts(&play("menu-updating", &[])), ["Updating…"]);
    let pressed = play("menu-update", &[&click(&offered, "update")]);
    assert!(!shows(&pressed, "menu"));
}

#[test]
fn moving_between_settings_never_moves_the_toolbar_tabs_or_headings() {
    let tabs = ["Auto-tagging", "Profiles", "Gardener", "Plugins"];
    let frame = |elements: &[serde_json::Value]| {
        let fixed = ["search-open", "back", "branch", "app-menu"];
        let tabs = tabs.map(|tab| format!("settings-{tab}"));
        let keys = fixed.into_iter().chain(tabs.iter().map(String::as_str));
        keys.map(|key| bounds(elements, key)).collect::<Vec<_>>()
    };
    let resting = play("settings", &[]);
    for tab in tabs {
        let click = click(&resting, &format!("settings-{tab}"));
        assert_eq!(
            frame(&play("settings", &[&click])),
            frame(&resting),
            "{tab}"
        );
    }
    let browsing = press("browse", &[]);
    for key in ["search-open", "branch", "app-menu"] {
        assert_eq!(bounds(&browsing, key), bounds(&resting, key), "{key}");
    }
    assert_eq!(bounds(&browsing, "filters"), bounds(&resting, "back"));
}

#[test]
fn asking_to_confirm_a_delete_never_moves_the_list() {
    for (resting, asking, rows) in [
        (
            "profiles",
            "profile-delete",
            ["profile-home", "profile-work", "profile-studio-nas"],
        ),
        (
            "trash-emptying",
            "trash",
            ["trash-screenshot", "trash-paper", "trash-book"],
        ),
    ] {
        let (resting, asking) = (play(resting, &[]), play(asking, &[]));
        for row in rows {
            assert_eq!(bounds(&resting, row), bounds(&asking, row), "{row}");
        }
    }
    let cancel = click(&play("profile-delete", &[]), "profile-keep-work");
    let kept = play("profile-delete", &[&cancel]);
    assert!(shows(&kept, "profile-use-work"));
}

#[test]
fn unsaved_gardener_settings_are_saved_before_suggestions_can_be_applied() {
    let run = |events: &[&str]| play_at("gardener", events, "1100x1300");
    let resting = run(&[]);
    let change = click(&resting, "gardener-provider-Ollama");
    let restore = click(&resting, "gardener-provider-OpenAI");
    let changed = run(&[&change]);
    assert!(shows(&changed, "gardener-save-run") && !shows(&changed, "garden-apply-all"));
    let restored = run(&[&change, &restore]);
    assert!(shows(&restored, "garden-apply-all") && !shows(&restored, "gardener-save-run"));
}

#[test]
fn choosing_an_llm_plugin_replaces_the_direct_model_settings() {
    let play = |events: &[&str]| play_at("gardener-llm", events, "1100x1000");
    let says = |elements: &[serde_json::Value], words: &str| {
        elements
            .iter()
            .filter_map(|element| element["text"].as_str())
            .any(|text| text.contains(words))
    };
    let direct = ["gardener-provider-Ollama", "gardener-base-url"];
    let delegated = play(&[]);
    assert!(says(&delegated, "OpenAI-Compatible LLM reads up to 60"));
    assert!(says(&delegated, "OpenAI-Compatible LLM is on"));
    assert!(!says(&delegated, "gpt-6-luna"));
    for key in direct {
        assert!(!shows(&delegated, key), "{key}");
    }
    for key in ["gardener-enabled", "gardener-max-items", "garden-run"] {
        assert!(shows(&delegated, key), "{key}");
    }

    let off = play(&[&click(&delegated, "gardener-source-llm-local")]);
    assert!(says(&off, "Local LLM is off") && shows(&off, "gardener-save"));

    let back = play(&[&click(&delegated, "gardener-source-direct")]);
    assert!(!shows(&back, "gardener-llm-note") && shows(&back, "gardener-save"));
    for key in direct {
        assert!(shows(&back, key), "{key}");
    }
}

#[test]
fn typing_a_new_secret_replaces_a_requested_removal() {
    let resting = play("plugin-form", &[]);
    let remove = click(&resting, "plugin-forget-2");
    let field = click(&resting, "plugin-field-2");
    let choice = |events: &[&str]| {
        let elements = play("plugin-form", events);
        let link = elements
            .iter()
            .find(|element| element["key"] == "plugin-forget-2");
        link.unwrap()["label"].as_str().unwrap().to_string()
    };
    assert_eq!(choice(&[&remove]), "Keep");
    let typing = r#""type":"type","text":"x""#;
    assert_eq!(choice(&[&remove, &field, typing]), "Remove");
}

fn overlap(a: [f64; 4], b: [f64; 4]) -> [f64; 4] {
    let (left, top) = (a[0].max(b[0]), a[1].max(b[1]));
    let right = (a[0] + a[2]).min(b[0] + b[2]);
    let bottom = (a[1] + a[3]).min(b[1] + b[3]);
    [left, top, (right - left).max(0.0), (bottom - top).max(0.0)]
}

fn misplaced(elements: &[serde_json::Value], window: [f64; 4]) -> Vec<String> {
    const SLACK: f64 = 10.5;
    let rect = |element: &serde_json::Value| {
        [0, 1, 2, 3].map(|side| element["rect"][side].as_f64().unwrap())
    };
    let by_path: HashMap<&str, &serde_json::Value> = elements
        .iter()
        .filter_map(|element| Some((element["path"].as_str()?, element)))
        .collect();
    let mut problems = Vec::new();
    let mut shown: Vec<(&str, [f64; 4])> = Vec::new();
    for element in elements {
        let role = element["role"].as_str().unwrap_or_default();
        let is_nameless =
            element["secure"] != true && element["label"].as_str().is_none_or(str::is_empty);
        if role == "textbox" && is_nameless {
            problems.push(format!("{} has no name", element["path"]));
        }
        let path = element["path"].as_str().unwrap();
        if !["text", "textbox", "button"].contains(&role) {
            continue;
        }
        let around: Vec<_> = path
            .match_indices('/')
            .filter_map(|(end, _)| by_path.get(&path[..end]).copied())
            .collect();
        let whole = rect(element);
        let visible = around
            .iter()
            .filter(|parent| parent["clips"] == true)
            .fold(whole, |visible, parent| overlap(visible, rect(parent)));
        if visible[2] < 1.0 || visible[3] < 1.0 {
            continue;
        }
        let panels = around.iter().filter(|parent| {
            parent["fill"]
                .as_str()
                .is_some_and(|fill| !fill.ends_with("00"))
        });
        for panel in panels.map(|panel| rect(panel)).chain([window]) {
            let inside = overlap(visible, panel);
            if visible[2] - inside[2] > SLACK || visible[3] - inside[3] > SLACK {
                problems.push(format!("{path} leaves its panel"));
            }
        }
        if whole[2] - visible[2] > 2.0 {
            problems.push(format!("{path} is cut off at the side"));
        }
        if role != "button" {
            let layer = |path: &str| path.split('/').nth(1).map(str::to_string);
            for (other, place) in &shown {
                let shared = overlap(visible, *place);
                if layer(other) == layer(path) && shared[2] > 2.0 && shared[3] > 4.0 {
                    problems.push(format!("{path} covers {other}"));
                }
            }
            shown.push((path, visible));
        }
    }
    problems
}

#[test]
fn long_content_never_leaves_its_panel_or_covers_other_text() {
    let listed = preview(&["--list-scenes"]);
    let scenes: Vec<&str> = listed
        .lines()
        .map(str::trim)
        .filter(|scene| scene.starts_with("long-") || scene.starts_with("capture"))
        .collect();
    assert!(scenes.len() > 20, "{listed}");
    let views: Vec<(&str, f64)> = scenes
        .iter()
        .flat_map(|scene| {
            let scrolls = scene.contains("focus") || scene.contains("detail");
            [Some((*scene, 560.0)), scrolls.then_some((*scene, 4000.0))]
        })
        .flatten()
        .collect();
    let problems: Vec<String> = std::thread::scope(|scope| {
        let runs: Vec<_> = (0..4)
            .map(|worker| {
                let views = views.iter().skip(worker).step_by(4);
                scope.spawn(move || {
                    views
                        .flat_map(|(scene, height)| {
                            let elements = play_at(scene, &[], &format!("860x{height}"));
                            misplaced(&elements, [0.0, 0.0, 860.0, *height])
                                .into_iter()
                                .map(move |problem| format!("{scene} at {height}: {problem}"))
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        runs.into_iter()
            .flat_map(|run| run.join().unwrap())
            .collect()
    });
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn save_dialog_scrolls_its_text_and_keeps_edits_when_clicked_outside() {
    let resting = play("long-capture-text", &[]);
    let place = |elements: &[serde_json::Value]| bounds(elements, "capture-text");
    let [_, top, _, _] = place(&resting);
    let wheel = r#""type":"wheel","x":550,"y":200,"dx":0,"dy":-200"#;
    let scrolled = play("long-capture-text", &[wheel]);
    assert!((top - place(&scrolled)[1] - 200.0).abs() < 1.0);

    let [x, y, w, h] = bounds(&play("capture-text", &[]), "capture-text-scroll");
    let into = format!(r#""type":"click","x":{},"y":{}"#, x + w / 2.0, y + h - 4.0);
    let mut lines = vec![into.clone()];
    for _ in 0..16 {
        lines.extend([r#""type":"type","text":"l""#.to_string(), key("Enter")]);
    }
    let lines: Vec<&str> = lines.iter().map(String::as_str).collect();
    let typed = play("capture-text", &lines);
    let [_, shown_top, _, shown] = bounds(&typed, "capture-text-scroll");
    let [_, text_top, _, text] = place(&typed);
    assert!(text > shown, "the text did not outgrow its box");
    assert!(
        text_top + text <= shown_top + shown + 1.0,
        "the caret is hidden"
    );

    let outside = r#""type":"click","x":20,"y":600"#;
    let edit = r#""type":"type","text":"x""#;
    assert!(shows(
        &play("capture-text", &[&into, edit, outside]),
        "capture"
    ));
    assert!(!shows(&play("capture-text", &[outside]), "capture"));

    let escape = key("Escape");
    assert!(!shows(&play("capture-text", &[&escape]), "capture"));
    let warned = [into.as_str(), edit, &escape];
    assert!(shows(&play("capture-text", &warned), "capture"));
    let left = [into.as_str(), edit, &escape, &escape];
    assert!(!shows(&play("capture-text", &left), "capture"));
}

#[test]
fn choosing_a_filter_never_resizes_the_filter_panel() {
    let open = click(&play("browse", &[]), "filters");
    let unfiltered = play("browse", &[&open]);
    let filtered = play("filters", &[]);
    assert!(!shows(&unfiltered, "filters-clear") && shows(&filtered, "filters-clear"));
    assert_eq!(bounds(&unfiltered, "menu"), bounds(&filtered, "menu"));
}
