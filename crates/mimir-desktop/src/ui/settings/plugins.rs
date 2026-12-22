use mimir_cli::garden::{CLASSIFIER_PLUGIN, GARDENER_PLUGIN};
use mimir_cli::plugin_settings::find_plugin;
use mimir_cli::vault::config_value;
use mimir_protocol::{PluginConfigFieldType, PluginInfo, UpdatePluginRequest};
use rune::{El, TextEdit, Tx, col, row, text};
use rune_kit::Switch;
use serde_json::{Map, Value};

use super::classifier::save_bar;
use super::{page_heading, part, waiting};
use crate::plugins::ClientPluginStatus;
use crate::recall::{Loadable, RecallCommand, Tone};
use crate::route::{Route, SettingsSection};
use crate::ui::icons;
use crate::ui::state::{Looks, Ui};
use crate::ui::theme;
use crate::ui::widgets::{
    Emphasis, banner, boxed, button, icon_button, input, labeled, link, panel, segment, segments,
    shelf, status, surfaced, toggle_row,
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
                .map_err(|expected| format!("{} needs {expected}", field.key))?,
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
                ui.settings.forget_server();
                ui.ensure_forms();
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

fn field_view(l: &Looks, index: usize, field: &ConfigField) -> El {
    match &field.control {
        Control::Toggle(on) => toggle_row(
            l,
            Switch::new(*on)
                .key(format!("plugin-field-{index}"))
                .label(field.key.clone())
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
            &field.key,
            if *on { "On" } else { "Off" },
        ),
        Control::Text { edit, forgets } => {
            let hint = match (field.is_secret, forgets) {
                (true, Some(_)) => SAVED_SECRET,
                (true, None) => "Not set",
                (false, _) => placeholder(field.field_type),
            };
            let field_input = boxed(
                l,
                input(l, &format!("plugin-field-{index}"), edit, hint)
                    .on_edit_opt(move |ui: &mut Ui| match field_of(ui, index) {
                        Some(ConfigField {
                            control: Control::Text { edit, .. },
                            ..
                        }) => Some(edit),
                        _ => None,
                    })
                    .on_input_change(|ui: &mut Ui, _| ui.settings.touch()),
            );
            let mut block = col().w_full().gap(8.0).child(field_input);
            if let Some(forgets) = forgets {
                let options = [(false, "Keep"), (true, "Clear")].map(|(choice, name)| {
                    segment(
                        l,
                        &format!("plugin-forget-{index}-{name}"),
                        name,
                        *forgets == choice,
                    )
                    .on_press(move |ui: &mut Ui| {
                        if let Some(ConfigField {
                            control: Control::Text { forgets, .. },
                            ..
                        }) = field_of(ui, index)
                        {
                            *forgets = Some(choice);
                        }
                        ui.settings.touch();
                    })
                });
                block = block.child(segments(l, options));
            }
            let hint = field.is_secret.then_some("secret");
            labeled(l, &field.key, hint, block)
        }
    }
}

fn form_view(l: &Looks, form: &PluginForm) -> El {
    let t = &l.theme;
    let mut page = col().w_full().gap(20.0).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                icon_button(l, "plugin-back", &icons::BACK, "Back to plugins")
                    .on_press(|ui: &mut Ui| ui.leave_plugin_form()),
            )
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(form.name.clone())
                            .font(theme::display(20.0))
                            .color(t.ink),
                    )
                    .child(
                        text(form.plugin_id.clone())
                            .font(theme::meta())
                            .color(t.faint),
                    ),
            ),
    );
    if let Some(problem) = &form.problem {
        page = page.child(banner(l, t.danger, problem));
    }
    if form.fields.is_empty() {
        page = page.child(
            text("This plugin has nothing to configure.")
                .font(theme::ui(14.0, 400.0))
                .color(t.soft),
        );
    }
    if !form.fields.is_empty() {
        page = page.child(panel(
            l,
            form.fields
                .iter()
                .enumerate()
                .map(|(index, field)| field_view(l, index, field)),
        ));
    }
    page.child(save_bar(
        l,
        form.is_saving,
        [
            button(l, "plugin-cancel", "Cancel", Emphasis::Ghost)
                .on_press(|ui: &mut Ui| ui.leave_plugin_form()),
            button(l, "plugin-save", "Save", Emphasis::Primary)
                .on_press(|ui: &mut Ui| ui.save_plugin_form()),
        ],
    ))
}

fn facts(l: &Looks, hooks: &[String], permissions: &[String]) -> Option<El> {
    let t = &l.theme;
    if hooks.is_empty() && permissions.is_empty() {
        return None;
    }
    let fact = |name: &str, values: &[String]| {
        row()
            .gap(6.0)
            .items_baseline()
            .child(
                text(name.to_string())
                    .font(theme::ui(12.5, 550.0))
                    .color(t.soft),
            )
            .child(
                text(values.join(", "))
                    .font(theme::ui(12.5, 400.0))
                    .color(t.faint)
                    .wrap()
                    .shrink(),
            )
    };
    let mut line = col().w_full().gap(3.0);
    if !hooks.is_empty() {
        line = line.child(fact("Runs on", hooks));
    }
    if !permissions.is_empty() {
        line = line.child(fact("May use", permissions));
    }
    Some(line)
}

fn plugin_row(
    l: &Looks,
    name: &str,
    (id, version): (&str, &str),
    facts: Option<El>,
    controls: El,
) -> El {
    let t = &l.theme;
    surfaced(row(), &t.card)
        .w_full()
        .px(18.0)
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
                    row()
                        .gap(12.0)
                        .items_baseline()
                        .child(
                            text(name.to_string())
                                .font(theme::title(14.5))
                                .color(t.ink)
                                .truncate()
                                .shrink(),
                        )
                        .child(
                            text(id.to_string())
                                .font(theme::meta())
                                .color(t.faint)
                                .truncate()
                                .shrink_by(2.0),
                        )
                        .child(
                            text(format!("version {version}"))
                                .font(theme::meta())
                                .color(t.faint),
                        ),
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
        .child(
            link(l, &format!("plugin-configure-{id}"), "Configure")
                .on_press(move |ui: &mut Ui, tx: &mut Tx| ui.configure_plugin(&id, tx)),
        )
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
        (&plugin.id, &plugin.version),
        facts(l, &plugin.hooks, &plugin.permissions),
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
    let mut facts = facts(l, &plugin.hooks, &plugin.permissions);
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
        (&plugin.id, &plugin.version),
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
        .child(page_heading(l, SettingsSection::Plugins))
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
