use mimir_cli::plugin_settings::{
    CLASSIFIER_PLUGIN, GARDENER_PLUGIN, classifier_settings, find_plugin, gardener_settings,
};
use rune::{El, col, row, text};

use super::state::{Looks, Ui};
use super::theme::{self, GUTTER, LEDGER_WIDTH, PAGE_WIDTH, SECTION_GAP, SHEET_INSET};
use super::widgets::{scroller, spinner, tab};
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
    let mut strip = row().w_full().gap(4.0).center_y();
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

pub fn page_heading(l: &Looks, section: SettingsSection) -> El {
    col().w_full().child(
        text(section_blurb(section))
            .font(theme::note(14.5))
            .color(l.theme.soft)
            .wrap(),
    )
}

pub fn part(
    l: &Looks,
    title: &str,
    detail: Option<&str>,
    content: impl IntoIterator<Item = El>,
) -> El {
    let t = &l.theme;
    let mut side = col().w(LEDGER_WIDTH).pt(SHEET_INSET).gap(4.0).child(
        text(title.to_string())
            .font(theme::title(15.0))
            .color(t.ink)
            .wrap(),
    );
    if let Some(detail) = detail {
        side = side.child(
            text(detail.to_string())
                .font(theme::ui(13.0, 400.0).lh(19.5))
                .color(t.faint)
                .wrap(),
        );
    }
    row().w_full().gap(24.0).items_start().child(side).child(
        col()
            .grow(1.0)
            .shrink()
            .min_w(0.0)
            .gap(16.0)
            .children(content),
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

#[must_use]
pub fn view(ui: &Ui, l: &Looks, section: SettingsSection) -> El {
    let t = &l.theme;
    let body = match section {
        SettingsSection::Classifier => classifier::view(ui, l),
        SettingsSection::Gardener => gardener::view(ui, l),
        SettingsSection::Profiles => profiles::view(ui, l),
        SettingsSection::Plugins => plugins::view(ui, l),
    };
    let page = col()
        .w_full()
        .max_w(PAGE_WIDTH)
        .child(
            text("Settings")
                .font(theme::display(28.0))
                .color(t.ink)
                .pb(16.0),
        )
        .child(tabs(l, section))
        .child(col().w_full().pt(20.0).child(body));
    col().w_full().grow(1.0).min_h(0.0).child(scroller(
        l,
        "settings-scroll",
        col()
            .w_full()
            .px(GUTTER)
            .pt(SECTION_GAP)
            .pb(80.0)
            .items_center()
            .child(page),
    ))
}
