use mimir_cli::plugin_settings::{
    CLASSIFIER_PLUGIN, GARDENER_PLUGIN, classifier_settings, find_plugin, gardener_settings,
};
use rune::{El, col, row, text};

use super::state::{Looks, Ui};
use super::theme::{self, CONTROL_HEIGHT, FIELD_HEIGHT, LEDGER_WIDTH, PAGE_START, PAGE_WIDTH};
use super::widgets::{ICON_INSET, scroller, spinner, tab};
use crate::recall::Loadable;
use crate::route::{Route, SettingsSection};

pub mod classifier;
pub mod gardener;
pub mod plugins;
pub mod profiles;

use classifier::AiForm;
use gardener::{Garden, GardenerForm};
use plugins::PluginForm;
use profiles::{Check, ProfileForm};

const PART_GAP: f32 = 24.0;
const SIDE_GAP: f32 = 24.0;
const FOOTER_PAD: f32 = 14.0;

#[derive(Default)]
pub struct Settings {
    pub classifier: Option<AiForm>,
    pub gardener: Option<GardenerForm>,
    pub garden: Garden,
    pub profile_form: Option<ProfileForm>,
    pub profile_delete: Option<String>,
    pub plugin_form: Option<PluginForm>,
}

impl Settings {
    pub fn touch(&mut self) {
        if let Some(form) = &mut self.classifier {
            form.problem = None;
        }
        if let Some(form) = &mut self.gardener {
            form.problem = None;
        }
        if let Some(form) = &mut self.plugin_form {
            form.problem = None;
        }
        if let Some(form) = &mut self.profile_form
            && !matches!(form.check, Check::Running)
        {
            form.check = Check::Idle;
        }
    }

    pub fn forget_server(&mut self) {
        self.classifier = None;
        self.gardener = None;
        self.garden = Garden::Idle;
        self.plugin_form = None;
    }
}

impl Ui {
    pub fn ensure_forms(&mut self) {
        let Some(plugins) = self.recall.plugins.ready() else {
            return;
        };
        if self.settings.classifier.is_none()
            && let Some(plugin) = find_plugin(plugins, CLASSIFIER_PLUGIN)
        {
            self.settings.classifier = Some(AiForm::new(classifier_settings(plugin)));
        }
        if self.settings.gardener.is_none()
            && let Some(plugin) = find_plugin(plugins, GARDENER_PLUGIN)
        {
            self.settings.gardener = Some(GardenerForm::new(gardener_settings(plugin)));
        }
    }
}

const fn section_blurb(section: SettingsSection) -> &'static str {
    match section {
        SettingsSection::Classifier => "Mímir can read each new item and tag it for you.",
        SettingsSection::Gardener => {
            "The gardener reads your library and suggests better tags and collections."
        }
        SettingsSection::Profiles => "Each profile is a library on a server this app can open.",
        SettingsSection::Plugins => "Plugins add steps to saving, tagging and previewing.",
    }
}

fn tabs(l: &Looks, active: SettingsSection) -> El {
    let mut strip = row().role("tablist").gap(22.0).center_y();
    for section in SettingsSection::ALL {
        strip = strip.child(
            tab(
                l,
                &format!("settings-{}", section.label()),
                section.label(),
                None,
                section == active,
            )
            .on_press(move |ui: &mut Ui, tx: &mut rune::Tx| {
                ui.navigate(Route::Settings(section), tx);
            }),
        );
    }
    strip
}

pub fn heading(content: impl IntoIterator<Item = El>) -> El {
    row()
        .w_full()
        .h(CONTROL_HEIGHT)
        .gap(8.0)
        .center_y()
        .children(content)
}

pub fn blurb(l: &Looks, section: SettingsSection) -> El {
    text(section_blurb(section))
        .font(theme::note(14.0))
        .color(l.theme.soft)
        .truncate()
        .grow(1.0)
        .shrink()
}

pub fn form_heading(l: &Looks, back: El, title: &str) -> [El; 2] {
    [
        back.ml(-ICON_INSET),
        text(title.to_string())
            .font(theme::display(18.0))
            .color(l.theme.ink)
            .truncate(),
    ]
}

pub fn part(
    l: &Looks,
    title: &str,
    detail: Option<&str>,
    content: impl IntoIterator<Item = El>,
) -> El {
    let t = &l.theme;
    let mut side = col().w(LEDGER_WIDTH).gap(4.0).child(
        text(title.to_string())
            .font(theme::title(15.0))
            .color(t.ink)
            .wrap_anywhere(),
    );
    if let Some(detail) = detail {
        side = side.child(
            text(detail.to_string())
                .font(theme::ui(13.0, 400.0).lh(19.5))
                .color(t.faint)
                .wrap_anywhere(),
        );
    }
    row()
        .w_full()
        .pt(PART_GAP)
        .gap(SIDE_GAP)
        .items_start()
        .border_sides([1.0, 0.0, 0.0, 0.0], t.line_strong)
        .child(side)
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(16.0)
                .children(content),
        )
}

pub fn field_row(l: &Looks, name: &str, hint: Option<&str>, control: El) -> El {
    let t = &l.theme;
    let name = text(name.to_string())
        .font(theme::ui(13.5, 500.0))
        .color(t.ink)
        .wrap_anywhere();
    let hint = hint.map(|hint| {
        text(hint.to_string())
            .font(theme::ui(12.5, 400.0))
            .color(t.faint)
            .wrap_anywhere()
    });
    row()
        .w_full()
        .gap(SIDE_GAP)
        .items_start()
        .child(col().w(LEDGER_WIDTH).pt(9.0).child(name).children(hint))
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .min_h(FIELD_HEIGHT)
                .justify_center()
                .child(control),
        )
}

pub fn waiting(l: &Looks, message: &str) -> El {
    row()
        .w_full()
        .py(28.0)
        .gap(10.0)
        .center()
        .child(spinner(l, 14.0))
        .child(
            text(message)
                .font(theme::ui(13.5, 400.0))
                .color(l.theme.faint),
        )
}

pub fn plugins_gate(ui: &Ui, l: &Looks, plugin_id: &str) -> El {
    match &ui.recall.plugins {
        Loadable::Failed(problem) => super::widgets::banner(l, l.theme.danger, problem),
        Loadable::Ready(_) => super::widgets::banner(
            l,
            l.theme.warning,
            &format!("This server has no {plugin_id} plugin."),
        ),
        Loadable::Empty | Loadable::Loading => waiting(l, "Loading plugins…"),
    }
}

const fn has_footer(ui: &Ui, section: SettingsSection) -> bool {
    match section {
        SettingsSection::Classifier => ui.settings.classifier.is_some(),
        SettingsSection::Gardener => ui.settings.gardener.is_some(),
        SettingsSection::Profiles => ui.settings.profile_form.is_some(),
        SettingsSection::Plugins => ui.settings.plugin_form.is_some(),
    }
}

#[must_use]
pub const fn footer_height(ui: &Ui, section: SettingsSection) -> f32 {
    if has_footer(ui, section) {
        CONTROL_HEIGHT + 2.0 * FOOTER_PAD
    } else {
        0.0
    }
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks, section: SettingsSection) -> El {
    let t = &l.theme;
    let body = match section {
        SettingsSection::Classifier => classifier::view(ui, l),
        SettingsSection::Gardener => gardener::view(ui, l),
        SettingsSection::Profiles => profiles::view(ui, l),
        SettingsSection::Plugins => plugins::view(ui, l),
    };
    let footer = match section {
        SettingsSection::Classifier => classifier::footer(ui, l),
        SettingsSection::Gardener => gardener::footer(ui, l),
        SettingsSection::Profiles => profiles::footer(ui, l),
        SettingsSection::Plugins => plugins::footer(ui, l),
    };
    let footer = footer.map(|actions| {
        row()
            .key("settings-actions")
            .w_full()
            .px(PAGE_START)
            .py(FOOTER_PAD)
            .justify_center()
            .border_sides([1.0, 0.0, 0.0, 0.0], t.line)
            .child(actions.max_w(PAGE_WIDTH))
    });
    let page = col()
        .w_full()
        .max_w(PAGE_WIDTH)
        .child(
            row()
                .w_full()
                .justify_between()
                .center_y()
                .child(text("Settings").font(theme::display(22.0)).color(t.ink))
                .child(tabs(l, section)),
        )
        .child(col().w_full().pt(20.0).child(body));
    col()
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroller(
            l,
            &format!("settings-{}-scroll", section.label()),
            col()
                .w_full()
                .items_center()
                .px(PAGE_START)
                .pt(PAGE_START - 8.0)
                .pb(PAGE_START)
                .child(page),
        ))
        .children(footer)
}
