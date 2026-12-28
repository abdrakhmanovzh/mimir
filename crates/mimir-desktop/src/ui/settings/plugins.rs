use mimir_cli::plugin_settings::{
    CLASSIFIER_PLUGIN, GARDENER_PLUGIN, classifier_settings, find_plugin, gardener_settings,
};
use mimir_cli::vault::config_value;
use mimir_protocol::{PluginConfigFieldType, PluginInfo, UpdatePluginRequest};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::Switch;
use serde_json::{Map, Value};

use super::classifier::AiForm;
use super::gardener::GardenerForm;
use super::{blurb, field_row, form_heading, heading, part, waiting};
use crate::plugins::ClientPluginStatus;
use crate::recall::{Loadable, RecallCommand, Tone};
use crate::route::{Route, SettingsSection};
use crate::ui::icons;
use crate::ui::state::{Looks, Ui};
use crate::ui::theme;
use crate::ui::widgets::{
    Emphasis, actions, banner, boxed, button, group, icon_button, input, link, listed,
    problem_word, shelf, status,
};

pub const SAVED_SECRET: &str = "Saved (leave blank to keep)";

enum Control {
    Toggle(bool),
    Text {
        edit: Box<TextEdit>,
        forgets: Option<bool>,
    },
}

struct ConfigField {
    key: String,
    name: String,
    field_type: PluginConfigFieldType,
    is_secret: bool,
    original: Option<Value>,
    control: Control,
}

pub struct PluginForm {
    plugin_id: String,
    name: String,
    fields: Vec<ConfigField>,
    pub problem: Option<String>,
    pub is_saving: bool,
}

impl PluginForm {
    #[must_use]
    pub fn new(plugin: &PluginInfo) -> Self {
        let fields = plugin
            .config_schema
            .iter()
            .map(|(key, spec)| {
                let original = plugin.config.get(key).filter(|value| !value.is_null());
                let is_configured = plugin.configured_secrets.contains(key);
                let control = match spec.field_type {
                    PluginConfigFieldType::Boolean => {
                        Control::Toggle(original.and_then(Value::as_bool).unwrap_or_default())
                    }
                    _ if spec.secret => Control::Text {
                        edit: Box::new(TextEdit::new("").secure()),
                        forgets: is_configured.then_some(false),
                    },
                    field_type => Control::Text {
                        edit: Box::new(TextEdit::new(initial_text(field_type, original))),
                        forgets: None,
                    },
                };
                ConfigField {
                    key: key.clone(),
                    name: readable(key),
                    field_type: spec.field_type,
                    is_secret: spec.secret,
                    original: original.cloned(),
                    control,
                }
            })
            .collect();
        Self {
            plugin_id: plugin.id.clone(),
            name: plugin.name.clone(),
            fields,
            problem: None,
            is_saving: false,
        }
    }

    fn request(&self) -> Result<UpdatePluginRequest, String> {
        let mut config = Map::new();
        for field in &self.fields {
            let value = match &field.control {
                Control::Toggle(on) => {
                    let value = Value::Bool(*on);
                    (field.original.as_ref() != Some(&value)).then_some(value)
                }
                Control::Text { edit, forgets } => Entry {
                    field_type: field.field_type,
                    is_secret: field.is_secret,
                    forgets: forgets.unwrap_or_default(),
                    original: field.original.as_ref(),
                }
                .value(&edit.text)
                .map_err(|expected| format!("{} needs {expected}", field.name))?,
            };
            if let Some(value) = value {
                config.insert(field.key.clone(), value);
            }
        }
        Ok(UpdatePluginRequest {
            enabled: None,
            config: Some(config),
        })
    }
}

fn readable(key: &str) -> String {
    let words: Vec<String> = key
        .split(['_', '-', '.'])
        .filter(|word| !word.is_empty())
        .enumerate()
        .map(|(index, word)| match word {
            "ai" | "api" | "id" | "ocr" | "url" => word.to_ascii_uppercase(),
            _ if index == 0 => {
                let (first, rest) = word.split_at(word.chars().next().map_or(0, char::len_utf8));
                first.to_uppercase() + rest
            }
            _ => word.to_string(),
        })
        .collect();
    words.join(" ")
}

fn has_settings(plugin: &PluginInfo) -> bool {
    !plugin.config_schema.is_empty()
        || [CLASSIFIER_PLUGIN, GARDENER_PLUGIN].contains(&plugin.id.as_str())
}

fn initial_text(field_type: PluginConfigFieldType, value: Option<&Value>) -> String {
    match (field_type, value) {
        (_, None) => String::new(),
        (PluginConfigFieldType::StringArray, Some(Value::Array(items))) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        (_, Some(Value::String(text))) => text.clone(),
        (_, Some(value)) => value.to_string(),
    }
}

const fn placeholder(field_type: PluginConfigFieldType) -> &'static str {
    match field_type {
        PluginConfigFieldType::Number => "A number, e.g. 0.8",
        PluginConfigFieldType::StringArray => "Separate with commas",
        PluginConfigFieldType::Object => "A JSON object, e.g. {\"key\": \"value\"}",
        PluginConfigFieldType::String | PluginConfigFieldType::Boolean => "",
    }
}

struct Entry<'a> {
    field_type: PluginConfigFieldType,
    is_secret: bool,
    forgets: bool,
    original: Option<&'a Value>,
}

impl Entry<'_> {
    fn value(&self, raw: &str) -> Result<Option<Value>, &'static str> {
        if self.forgets {
            return Ok(Some(Value::Null));
        }
        let trimmed = raw.trim();
        if self.is_secret {
            return Ok((!trimmed.is_empty()).then(|| Value::String(trimmed.to_string())));
        }
        let is_blank_value = trimmed.is_empty()
            && matches!(
                self.field_type,
                PluginConfigFieldType::Number | PluginConfigFieldType::Object
            );
        if is_blank_value {
            return Ok(self.original.map(|_| Value::Null));
        }
        let value = config_value(self.field_type, raw)?;
        Ok((self.original != Some(&value)).then_some(value))
    }
}

impl Ui {
    pub fn toggle_plugin(&mut self, plugin_id: String, enables: bool) {
        let Some(live) = self.live.clone() else {
            return;
        };
        let request = UpdatePluginRequest {
            enabled: Some(enables),
            config: None,
        };
        let updated = live.recall.update_plugin(plugin_id, request);
        live.then(updated, |ui, updated, _| match updated {
            Ok(plugin) => {
                let change = if plugin.enabled {
                    "Enabled"
                } else {
                    "Disabled"
                };
                match plugin.id.as_str() {
                    CLASSIFIER_PLUGIN => {
                        ui.settings.classifier = Some(AiForm::new(classifier_settings(&plugin)));
                    }
                    GARDENER_PLUGIN => {
                        ui.settings.gardener = Some(GardenerForm::new(gardener_settings(&plugin)));
                    }
                    _ => {}
                }
                ui.notify(Tone::Success, format!("{change} {}", plugin.name));
            }
            Err(err) => ui.notify(Tone::Error, err.to_string()),
        });
    }

    pub fn configure_plugin(&mut self, plugin_id: &str, tx: &mut Tx) {
        match plugin_id {
            CLASSIFIER_PLUGIN => self.navigate(Route::Settings(SettingsSection::Classifier), tx),
            GARDENER_PLUGIN => self.navigate(Route::Settings(SettingsSection::Gardener), tx),
            _ => {
                let form = self
                    .recall
                    .plugins
                    .ready()
                    .and_then(|plugins| find_plugin(plugins, plugin_id))
                    .map(PluginForm::new);
                if form.is_some() {
                    self.settings.plugin_form = form;
                }
            }
        }
    }

    pub fn leave_plugin_form(&mut self) {
        self.settings.plugin_form = None;
    }

    pub fn save_plugin_form(&mut self) {
        let (Some(form), Some(live)) = (&mut self.settings.plugin_form, self.live.clone()) else {
            return;
        };
        if form.is_saving {
            return;
        }
        let request = match form.request() {
            Ok(request) => request,
            Err(problem) => {
                form.problem = Some(problem);
                return;
            }
        };
        if request.config.as_ref().is_some_and(Map::is_empty) {
            let message = format!("Nothing changed in {}", form.name);
            self.settings.plugin_form = None;
            self.notify(Tone::Success, message);
            return;
        }
        form.is_saving = true;
        form.problem = None;
        let updated = live.recall.update_plugin(form.plugin_id.clone(), request);
        live.then(updated, |ui, updated, _| match updated {
            Ok(plugin) => {
                ui.settings.plugin_form = None;
                ui.notify(
                    Tone::Success,
                    format!("Saved the settings of {}", plugin.name),
                );
            }
            Err(err) => match &mut ui.settings.plugin_form {
                Some(form) => {
                    form.is_saving = false;
                    form.problem = Some(err.to_string());
                }
                None => ui.notify(
                    Tone::Error,
                    format!("The plugin settings were not saved: {err}"),
                ),
            },
        });
    }

    pub fn reload_plugins(&self) {
        self.send(RecallCommand::LoadPlugins);
    }
}

fn field_of(ui: &mut Ui, index: usize) -> Option<&mut ConfigField> {
    ui.settings.plugin_form.as_mut()?.fields.get_mut(index)
}

fn forget_secret(ui: &mut Ui, index: usize, forgetting: bool) {
    if let Some(ConfigField {
        control: Control::Text { edit, forgets },
        ..
    }) = field_of(ui, index)
        && forgets.is_some()
    {
        *forgets = Some(forgetting);
        if forgetting {
            edit.clear();
        }
    }
    ui.settings.touch();
}

fn field_view(l: &Looks, index: usize, field: &ConfigField) -> El {
    let key = format!("plugin-field-{index}");
    let control = match &field.control {
        Control::Toggle(on) => row().child(
            Switch::new(*on)
                .key(key)
                .label(field.name.clone())
                .hide_label()
                .on_toggle(move |ui: &mut Ui| {
                    if let Some(ConfigField {
                        control: Control::Toggle(on),
                        ..
                    }) = field_of(ui, index)
                    {
                        *on = !*on;
                    }
                    ui.settings.touch();
                })
                .build(&l.kit),
        ),
        Control::Text { edit, forgets } => {
            let hint = match (field.is_secret, forgets) {
                (true, Some(true)) => "Removed when you save",
                (true, Some(false)) => SAVED_SECRET,
                (true, None) => "Not set",
                (false, _) => placeholder(field.field_type),
            };
            let field_input = input(l, &key, edit, hint)
                .label(field.name.clone())
                .on_edit_opt(move |ui: &mut Ui| match field_of(ui, index) {
                    Some(ConfigField {
                        control: Control::Text { edit, .. },
                        ..
                    }) => Some(edit),
                    _ => None,
                })
                .on_input_change(move |ui: &mut Ui, _| forget_secret(ui, index, false));
            boxed(l, field_input).children(forgets.map(|forgets| {
                let name = if forgets { "Keep" } else { "Remove" };
                link(l, &format!("plugin-forget-{index}"), name)
                    .mr(4.0)
                    .on_press(move |ui: &mut Ui| forget_secret(ui, index, !forgets))
            }))
        }
    };
    field_row(l, &field.name, None, control)
}

fn form_view(l: &Looks, form: &PluginForm) -> El {
    let t = &l.theme;
    let back = icon_button(l, "plugin-back", &icons::BACK, "Back to plugins")
        .on_press(|ui: &mut Ui| ui.leave_plugin_form());
    let id = text(form.plugin_id.clone())
        .font(theme::meta())
        .color(t.faint)
        .truncate()
        .shrink();
    let page = col().w_full().gap(24.0).child(heading(
        form_heading(l, back, &form.name).into_iter().chain([id]),
    ));
    page.child(group(
        form.fields
            .iter()
            .enumerate()
            .map(|(index, field)| field_view(l, index, field)),
    ))
}

pub fn footer(ui: &Ui, l: &Looks) -> Option<El> {
    let form = ui.settings.plugin_form.as_ref()?;
    Some(actions(
        l,
        problem_word(l, form.is_saving, form.problem.as_ref()),
        [
            button(l, "plugin-cancel", "Cancel", Emphasis::Ghost)
                .on_press(|ui: &mut Ui| ui.leave_plugin_form()),
            button(l, "plugin-save", "Save", Emphasis::Primary)
                .on_press(|ui: &mut Ui| ui.save_plugin_form()),
        ],
    ))
}

fn access(permission: &str) -> &str {
    match permission {
        "items.read" => "reads your items",
        "items.write" => "changes your items",
        "items.enrich" => "adds details to items",
        "blobs.read" => "opens saved files",
        "blobs.write" => "saves files",
        "network" => "uses the internet",
        "network.local" => "uses your local network",
        "ui.commands" => "adds commands",
        "ui.preview" => "adds to item pages",
        "auth.provide" => "handles sign-in",
        "env.read" => "reads environment variables",
        "kv" => "keeps its own data",
        "plugins.call" => "runs other plugins",
        other => other,
    }
}

fn facts(l: &Looks, permissions: &[String]) -> Option<El> {
    let mut words: Vec<&str> = permissions.iter().map(|name| access(name)).collect();
    words.dedup();
    let mut sentence = words.join(", ");
    let first = sentence.get_mut(..1)?;
    first.make_ascii_uppercase();
    Some(
        text(sentence)
            .font(theme::ui(13.0, 400.0))
            .color(l.theme.faint)
            .wrap_anywhere(),
    )
}

fn details(id: &str, version: &str, hooks: &[String]) -> String {
    let hooks = hooks.join(", ");
    format!("{id} {version}  {hooks}")
}

fn plugin_row(l: &Looks, name: &str, details: String, facts: Option<El>, controls: El) -> El {
    let t = &l.theme;
    listed(l, row())
        .py(16.0)
        .gap(16.0)
        .center_y()
        .child(
            col()
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .gap(6.0)
                .child(
                    text(name.to_string())
                        .font(theme::title(14.5))
                        .color(t.ink)
                        .truncate()
                        .help(details),
                )
                .children(facts),
        )
        .child(controls)
}

fn server_plugin(l: &Looks, plugin: &PluginInfo) -> El {
    let id = plugin.id.clone();
    let enables = !plugin.enabled;
    let toggled = id.clone();
    let controls = row()
        .gap(10.0)
        .center_y()
        .children(has_settings(plugin).then(|| {
            link(l, &format!("plugin-configure-{id}"), "Configure")
                .on_press(move |ui: &mut Ui, tx: &mut Tx| ui.configure_plugin(&id, tx))
        }))
        .child(
            Switch::new(plugin.enabled)
                .key(format!("plugin-enabled-{toggled}"))
                .label(format!("Enable {}", plugin.name))
                .hide_label()
                .on_toggle(move |ui: &mut Ui| ui.toggle_plugin(toggled.clone(), enables))
                .build(&l.kit),
        );
    plugin_row(
        l,
        &plugin.name,
        details(&plugin.id, &plugin.version, &plugin.hooks),
        facts(l, &plugin.permissions),
        controls,
    )
    .key(format!("plugin-{}", plugin.id))
}

fn client_plugin(l: &Looks, plugin: &ClientPluginStatus) -> El {
    let t = &l.theme;
    let (state, color) = match (&plugin.error, plugin.enabled) {
        (Some(_), _) => ("Failed to load", t.danger),
        (None, true) => ("Running", t.success),
        (None, false) => ("Off", t.faint),
    };
    let mut facts = facts(l, &plugin.permissions);
    if let Some(error) = &plugin.error {
        facts = Some(
            col()
                .w_full()
                .gap(8.0)
                .children(facts)
                .child(banner(l, t.danger, error)),
        );
    }
    plugin_row(
        l,
        &plugin.name,
        details(&plugin.id, &plugin.version, &plugin.hooks),
        facts,
        status(l, state, color),
    )
    .key(format!("client-plugin-{}", plugin.id))
}

fn list(ui: &Ui, l: &Looks) -> El {
    let t = &l.theme;
    let quiet = |message: &str| {
        text(message.to_string())
            .font(theme::ui(14.0, 400.0))
            .color(t.faint)
    };
    let server = match &ui.recall.plugins {
        Loadable::Empty | Loadable::Loading => waiting(l, "Loading plugins…"),
        Loadable::Failed(problem) => banner(l, t.danger, problem),
        Loadable::Ready(plugins) if plugins.is_empty() => quiet("This server runs no plugins."),
        Loadable::Ready(plugins) => shelf(plugins.iter().map(|plugin| server_plugin(l, plugin))),
    };
    let local = if ui.client_plugins.is_empty() {
        quiet("No desktop plugins are installed.")
    } else {
        shelf(
            ui.client_plugins
                .iter()
                .map(|plugin| client_plugin(l, plugin)),
        )
    };
    col()
        .w_full()
        .gap(24.0)
        .child(heading([blurb(l, SettingsSection::Plugins)]))
        .child(part(
            l,
            "On the server",
            Some("Shared by every app that opens this library."),
            [server],
        ))
        .child(part(
            l,
            "In this app",
            Some("Run only in this desktop app."),
            [local],
        ))
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks) -> El {
    match &ui.settings.plugin_form {
        Some(form) => form_view(l, form),
        None => list(ui, l),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn entries_send_only_what_changed_and_secrets_stay_unless_replaced_or_cleared() {
        use PluginConfigFieldType::{Number, Object, String, StringArray};
        let model = json!("m1");
        let limit = json!(40);
        let tags = json!(["rust", "ai"]);
        let entry = |field_type, is_secret, forgets, original| Entry {
            field_type,
            is_secret,
            forgets,
            original,
        };
        let cases = [
            (entry(String, false, false, Some(&model)), "m1", Ok(None)),
            (
                entry(String, false, false, Some(&model)),
                "m2",
                Ok(Some(json!("m2"))),
            ),
            (entry(Number, false, false, Some(&limit)), "40", Ok(None)),
            (
                entry(Number, false, false, Some(&limit)),
                " ",
                Ok(Some(Value::Null)),
            ),
            (entry(Number, false, false, None), "", Ok(None)),
            (entry(Number, false, false, None), "lots", Err("a number")),
            (
                entry(StringArray, false, false, Some(&tags)),
                "rust, ai",
                Ok(None),
            ),
            (
                entry(StringArray, false, false, Some(&tags)),
                "",
                Ok(Some(json!([]))),
            ),
            (entry(Object, false, false, None), "[1]", Err("JSON object")),
            (entry(String, true, false, None), "  ", Ok(None)),
            (
                entry(String, true, false, None),
                " sk-1 ",
                Ok(Some(json!("sk-1"))),
            ),
            (
                entry(String, true, true, None),
                "sk-ignored",
                Ok(Some(Value::Null)),
            ),
        ];
        for (entry, raw, expected) in cases {
            match (entry.value(raw), expected) {
                (Ok(value), Ok(expected)) => assert_eq!(value, expected, "{raw:?}"),
                (Err(message), Err(expected)) => assert!(message.contains(expected), "{raw:?}"),
                (actual, expected) => panic!("{raw:?}: {actual:?} is not {expected:?}"),
            }
        }
    }
}
