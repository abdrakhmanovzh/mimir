use std::collections::HashSet;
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
        "detail",
        "detail-light",
        "lightbox",
        "palette",
        "capture",
        "trash",
        "settings",
        "settings-light",
        "gardener",
        "profiles",
        "plugins",
        "plugin-form",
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
    assert!(luminance(&browse, 1090, 4) < 200);
    assert!(luminance(&light, 1090, 4) > 600);
}
