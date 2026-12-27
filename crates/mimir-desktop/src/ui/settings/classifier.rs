use mimir_cli::ai::draft::{AiDraft, KeyKind};
use mimir_cli::ai::{AiPreset, PRESETS, SavedKey, matching_preset};
use mimir_cli::plugin_settings::{
    CLASSIFIER_PLUGIN, SavedClassifier, SettingsChange, classifier_request, classifier_settings,
    validate_classifier,
};
use mimir_platform::AiClassifierSettings;
use rune::{El, TextEdit, col, row, text};
use rune_kit::Switch;

use super::{blurb, heading, part, plugins_gate};
use crate::recall::Tone;
use crate::route::SettingsSection;
use crate::ui::state::{Looks, Ui};
use crate::ui::theme::{self, FIELD_HEIGHT};
use crate::ui::widgets::{
    Emphasis, actions, button, group, labeled, segment, segments, settings_word, text_field,
    toggle_row,
};

pub struct AiForm {
    saved: SavedClassifier,
    pub enabled: bool,
    pub key: KeyKind,
    pub protocol: TextEdit,
    pub base_url: TextEdit,
    pub model: TextEdit,
    pub api_key: TextEdit,
    pub api_key_env: TextEdit,
    pub tags: TextEdit,
    pub tag_threshold: TextEdit,
    pub problem: Option<String>,
    pub is_saving: bool,
}

impl AiForm {
    #[must_use]
    pub fn new(saved: SavedClassifier) -> Self {
        let draft = AiDraft::from(&saved);
        Self {
            saved,
            enabled: draft.enabled,
            key: draft.key,
            protocol: TextEdit::new(draft.protocol),
            base_url: TextEdit::new(draft.base_url),
            model: TextEdit::new(draft.model),
            api_key: TextEdit::new("").secure(),
            api_key_env: TextEdit::new(draft.api_key_env),
            tags: TextEdit::new(draft.tags),
            tag_threshold: TextEdit::new(draft.tag_threshold),
            problem: None,
            is_saving: false,
        }
    }

    fn draft(&self) -> AiDraft {
        AiDraft {
            enabled: self.enabled,
            protocol: self.protocol.text.clone(),
            base_url: self.base_url.text.clone(),
            model: self.model.text.clone(),
            key: self.key,
            api_key: self.api_key.text.clone(),
            api_key_env: self.api_key_env.text.clone(),
            tags: self.tags.text.clone(),
            tag_threshold: self.tag_threshold.text.clone(),
        }
    }

    pub fn is_changed(&self) -> bool {
        self.draft() != AiDraft::from(&self.saved)
    }

    fn provider(&self) -> Option<AiPreset> {
        matching_preset(&self.base_url.text, &self.protocol.text)
    }

    pub fn choose_provider(&mut self, provider: Option<AiPreset>) {
        let mut draft = self.draft();
        draft.choose_provider(provider, &self.saved);
        self.protocol.replace_text(draft.protocol);
        self.base_url.replace_text(draft.base_url);
        self.model.replace_text(draft.model);
        self.api_key.replace_text(draft.api_key);
        self.key = draft.key;
        self.problem = None;
    }

    fn change(&self) -> Result<SettingsChange<AiClassifierSettings>, String> {
        let change = self.draft().into_change(&self.saved)?;
        validate_classifier(&change.settings)?;
        Ok(change)
    }
}

impl Ui {
    pub fn save_classifier(&mut self) {
        let (Some(form), Some(live)) = (&mut self.settings.classifier, self.live.clone()) else {
            return;
        };
        if form.is_saving {
            return;
        }
        let change = match form.change() {
            Ok(change) => change,
            Err(problem) => {
                form.problem = Some(problem);
                return;
            }
        };
        form.is_saving = true;
        form.problem = None;
        let updated = live
            .recall
            .update_plugin(CLASSIFIER_PLUGIN.to_string(), classifier_request(&change));
        live.then(updated, |ui, updated, _| match updated {
            Ok(plugin) => {
                ui.settings.classifier = Some(AiForm::new(classifier_settings(&plugin)));
                let state = if plugin.enabled { "on" } else { "off" };
                ui.notify(Tone::Success, format!("Auto-tagging is {state}"));
            }
            Err(err) => match &mut ui.settings.classifier {
                Some(form) => {
                    form.is_saving = false;
                    form.problem = Some(err.to_string());
                }
                None => ui.notify(
                    Tone::Error,
                    format!("The auto-tagging settings were not saved: {err}"),
                ),
            },
        });
    }
}

const fn form_of(ui: &mut Ui) -> Option<&mut AiForm> {
    ui.settings.classifier.as_mut()
}

pub fn key_fields(
    l: &Looks,
    prefix: &str,
    key: KeyKind,
    summary: &str,
    choose: fn(&mut Ui, KeyKind),
    fields: (&TextEdit, &TextEdit),
    lenses: (crate::ui::widgets::Lens, crate::ui::widgets::Lens),
) -> El {
    let kinds = [
        (KeyKind::None, "No key"),
        (KeyKind::Saved, "Stored on server"),
        (KeyKind::Env, "Environment variable"),
    ];
    let options = kinds.map(|(kind, name)| {
        segment(l, &format!("{prefix}-key-{name}"), name, kind == key)
            .on_press(move |ui: &mut Ui| choose(ui, kind))
    });
    let mut block = col()
        .w_full()
        .gap(8.0)
        .child(segments(l, "API key", options));
    match key {
        KeyKind::None => {
            block = block.child(
                row().h(FIELD_HEIGHT).center_y().child(
                    text("Requests are sent without a key.")
                        .font(theme::ui(13.0, 400.0))
                        .color(l.theme.faint),
                ),
            );
        }
        KeyKind::Saved => {
            let hint = if summary == "saved" {
                "Saved (leave blank to keep)"
            } else {
                "Paste the API key"
            };
            block = block.child(text_field(
                l,
                (&format!("{prefix}-api-key"), "API key"),
                fields.0,
                hint,
                lenses.0,
            ));
        }
        KeyKind::Env => {
            block = block.child(text_field(
                l,
                (&format!("{prefix}-api-key-env"), "API key"),
                fields.1,
                "MIMIR_AI_KEY",
                lenses.1,
            ));
        }
    }
    labeled(l, "API key", Some(&format!("currently {summary}")), block)
}

#[must_use]
fn provider_picker(l: &Looks, form: &AiForm) -> El {
    let provider = form.provider();
    let presets = PRESETS
        .into_iter()
        .map(Some)
        .chain([None])
        .map(|preset| {
            let name = preset.map_or("Custom", |preset| preset.name);
            segment(l, &format!("ai-provider-{name}"), name, preset == provider).on_press(
                move |ui: &mut Ui| {
                    if let Some(form) = form_of(ui) {
                        form.choose_provider(preset);
                    }
                },
            )
        })
        .collect::<Vec<_>>();
    labeled(l, "Provider", None, segments(l, "Provider", presets))
}

fn enabled_switch(l: &Looks, form: &AiForm) -> El {
    toggle_row(
        l,
        Switch::new(form.enabled)
            .key("ai-enabled")
            .label("Tag new items automatically")
            .hide_label()
            .on_toggle(|ui: &mut Ui| {
                if let Some(form) = form_of(ui) {
                    form.enabled = !form.enabled;
                    form.problem = None;
                }
            })
            .build(&l.kit),
        "Tag new items automatically",
        "Runs on the server whenever something is saved or reprocessed.",
    )
}

fn vocabulary_panel(l: &Looks, form: &AiForm) -> El {
    group([
        labeled(
            l,
            "Allowed tags",
            Some("separate with commas"),
            text_field(
                l,
                ("ai-tags", "Allowed tags"),
                &form.tags,
                "design, reading, travel",
                |ui| form_of(ui).map(|form| &mut form.tags),
            ),
        ),
        labeled(
            l,
            "Tag threshold",
            Some("from 0 to 1"),
            text_field(
                l,
                ("ai-threshold", "Tag threshold"),
                &form.tag_threshold,
                "0.8",
                |ui| form_of(ui).map(|form| &mut form.tag_threshold),
            ),
        ),
    ])
}

pub fn view(ui: &Ui, l: &Looks) -> El {
    let page = col()
        .w_full()
        .gap(24.0)
        .child(heading([blurb(l, SettingsSection::Classifier)]));
    let Some(form) = &ui.settings.classifier else {
        return page.child(plugins_gate(ui, l, CLASSIFIER_PLUGIN));
    };
    let summary = SavedKey::from(&form.saved).summary();
    page.child(part(
        l,
        "When it runs",
        None,
        [group([enabled_switch(l, form)])],
    ))
    .child(part(
        l,
        "Model",
        Some("The service that reads each item and proposes tags."),
        [group([
            provider_picker(l, form),
            labeled(
                l,
                "Base URL",
                None,
                text_field(
                    l,
                    ("ai-base-url", "Base URL"),
                    &form.base_url,
                    "https://…/v1",
                    |ui| form_of(ui).map(|form| &mut form.base_url),
                ),
            ),
            row()
                .w_full()
                .gap(16.0)
                .child(col().grow(1.0).shrink().min_w(0.0).child(labeled(
                    l,
                    "Protocol",
                    None,
                    text_field(
                        l,
                        ("ai-protocol", "Protocol"),
                        &form.protocol,
                        "openai",
                        |ui| form_of(ui).map(|form| &mut form.protocol),
                    ),
                )))
                .child(col().grow(1.0).shrink().min_w(0.0).child(labeled(
                    l,
                    "Model",
                    None,
                    text_field(l, ("ai-model", "Model"), &form.model, "model name", |ui| {
                        form_of(ui).map(|form| &mut form.model)
                    }),
                ))),
            key_fields(
                l,
                "ai",
                form.key,
                &summary,
                |ui, kind| {
                    if let Some(form) = form_of(ui) {
                        form.key = kind;
                        form.problem = None;
                    }
                },
                (&form.api_key, &form.api_key_env),
                (
                    |ui| form_of(ui).map(|form| &mut form.api_key),
                    |ui| form_of(ui).map(|form| &mut form.api_key_env),
                ),
            ),
        ])],
    ))
    .child(part(
        l,
        "Vocabulary",
        Some("The tags it may choose from, and how sure it must be."),
        [vocabulary_panel(l, form)],
    ))
}

pub fn footer(ui: &Ui, l: &Looks) -> Option<El> {
    let form = ui.settings.classifier.as_ref()?;
    Some(actions(
        l,
        settings_word(l, form.is_saving, form.problem.as_ref(), form.is_changed()),
        [button(
            l,
            "ai-save",
            "Save",
            if form.is_changed() {
                Emphasis::Primary
            } else {
                Emphasis::Quiet
            },
        )
        .on_press(|ui: &mut Ui| ui.save_classifier())],
    ))
}
