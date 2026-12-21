use gpui::{
    App, Context, Div, Entity, FocusHandle, Focusable, ScrollHandle, SharedString, Window, div,
    prelude::*,
};
use mimir_protocol::{PluginConfigFieldType, PluginInfo, UpdatePluginRequest};
use serde_json::{Map, Value};

use super::form::{button, choices, field, heading, neighbor, page};
use super::launcher::Launcher;
use super::results::{banner, pill};
use super::text_input::TextInput;
use super::theme;
use mimir_cli::presentation::single_line;
use mimir_cli::vault::config_value;

pub const SAVED_SECRET: &str = "Saved (leave blank to keep)";
const SWITCH: [(bool, &str); 2] = [(true, "On"), (false, "Off")];
const FORGET: [(bool, &str); 2] = [(false, "Keep"), (true, "Clear")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginChoice {
    Toggle { field: usize, on: bool },
    Forget { field: usize, forgets: bool },
}

enum Control {
    Toggle {
        on: bool,
        focus: FocusHandle,
    },
    Text {
        input: Entity<TextInput>,
        forget: Option<(bool, FocusHandle)>,
    },
}

struct ConfigField {
    key: SharedString,
    field_type: PluginConfigFieldType,
    is_secret: bool,
    original: Option<Value>,
    control: Control,
}

pub struct PluginForm {
    pub plugin_id: String,
    name: String,
    fields: Vec<ConfigField>,
    focus: FocusHandle,
    pub problem: Option<String>,
    pub is_saving: bool,
    scroll: ScrollHandle,
}

impl PluginForm {
    pub fn new(plugin: &PluginInfo, cx: &mut App) -> Self {
        let fields = plugin
            .config_schema
            .iter()
            .map(|(key, spec)| {
                let original = plugin.config.get(key).filter(|value| !value.is_null());
                let is_configured = plugin.configured_secrets.contains(key);
                let control = match spec.field_type {
                    PluginConfigFieldType::Boolean => Control::Toggle {
                        on: original.and_then(Value::as_bool).unwrap_or_default(),
                        focus: cx.focus_handle(),
                    },
                    _ if spec.secret => Control::Text {
                        input: cx.new(|cx| {
                            let placeholder = if is_configured {
                                SAVED_SECRET
                            } else {
                                "Not set"
                            };
                            TextInput::masked(placeholder, cx)
                        }),
                        forget: is_configured.then(|| (false, cx.focus_handle())),
                    },
                    field_type => {
                        let text = initial_text(field_type, original);
                        Control::Text {
                            input: cx.new(|cx| {
                                TextInput::single_line(placeholder(field_type), &text, cx)
                            }),
                            forget: None,
                        }
                    }
                };
                ConfigField {
                    key: key.clone().into(),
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
            focus: cx.focus_handle(),
            problem: None,
            is_saving: false,
            scroll: ScrollHandle::new(),
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn inputs(&self) -> Vec<Entity<TextInput>> {
        self.fields
            .iter()
            .filter_map(|field| match &field.control {
                Control::Text { input, .. } => Some(input.clone()),
                Control::Toggle { .. } => None,
            })
            .collect()
    }

    pub fn focus_targets(&self, cx: &App) -> Vec<FocusHandle> {
        let mut targets = Vec::new();
        for field in &self.fields {
            match &field.control {
                Control::Toggle { focus, .. } => targets.push(focus.clone()),
                Control::Text { input, forget } => {
                    targets.push(input.focus_handle(cx));
                    targets.extend(forget.as_ref().map(|(_, focus)| focus.clone()));
                }
            }
        }
        if targets.is_empty() {
            targets.push(self.focus.clone());
        }
        targets
    }

    pub fn initial_focus(&self, cx: &App) -> FocusHandle {
        self.focus_targets(cx)
            .into_iter()
            .next()
            .unwrap_or_else(|| self.focus.clone())
    }

    pub fn choose(&mut self, choice: PluginChoice, window: &mut Window, cx: &mut App) {
        self.problem = None;
        let (index, value) = match choice {
            PluginChoice::Toggle { field, on } => (field, on),
            PluginChoice::Forget { field, forgets } => (field, forgets),
        };
        let Some(field) = self.fields.get_mut(index) else {
            return;
        };
        match &mut field.control {
            Control::Toggle { on, focus } => {
                *on = value;
                window.focus(focus, cx);
            }
            Control::Text {
                forget: Some((forgets, focus)),
                ..
            } => {
                *forgets = value;
                window.focus(focus, cx);
            }
            Control::Text { forget: None, .. } => {}
        }
    }

    pub fn neighbor_choice(&self, is_forward: bool, window: &Window) -> Option<PluginChoice> {
        self.fields
            .iter()
            .enumerate()
            .find_map(|(index, field)| match &field.control {
                Control::Toggle { on, focus } if focus.is_focused(window) => {
                    Some(PluginChoice::Toggle {
                        field: index,
                        on: neighbor(&SWITCH, *on, is_forward),
                    })
                }
                Control::Text {
                    forget: Some((forgets, focus)),
                    ..
                } if focus.is_focused(window) => Some(PluginChoice::Forget {
                    field: index,
                    forgets: neighbor(&FORGET, *forgets, is_forward),
                }),
                _ => None,
            })
    }

    pub fn request(&self, cx: &App) -> Result<UpdatePluginRequest, String> {
        let mut config = Map::new();
        for field in &self.fields {
            let value = match &field.control {
                Control::Toggle { on, .. } => {
                    let value = Value::Bool(*on);
                    (field.original.as_ref() != Some(&value)).then_some(value)
                }
                Control::Text { input, forget } => {
                    let entry = Entry {
                        field_type: field.field_type,
                        is_secret: field.is_secret,
                        forgets: forget.as_ref().is_some_and(|(forgets, _)| *forgets),
                        original: field.original.as_ref(),
                    };
                    entry
                        .value(input.read(cx).text())
                        .map_err(|expected| format!("{} needs {expected}", field.key))?
                }
            };
            if let Some(value) = value {
                config.insert(field.key.to_string(), value);
            }
        }
        Ok(UpdatePluginRequest {
            enabled: None,
            config: Some(config),
        })
    }

    pub fn render(&self, window: &Window, cx: &Context<Launcher>) -> Div {
        page(
            div()
                .child(
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap_2()
                        .child(heading(self.name.clone()))
                        .children(self.is_saving.then(|| pill(theme::TEAL, "saving"))),
                )
                .children(
                    self.problem
                        .as_ref()
                        .map(|problem| banner(theme::DANGER, single_line(problem).into())),
                )
                .children(
                    self.fields
                        .iter()
                        .enumerate()
                        .map(|(index, field)| render_field(index, field, window, cx)),
                )
                .child(render_buttons(cx)),
            &self.scroll,
        )
    }
}

fn render_field(
    index: usize,
    config: &ConfigField,
    window: &Window,
    cx: &Context<Launcher>,
) -> Div {
    match &config.control {
        Control::Toggle { on, focus } => div().child(choices(
            config.key.clone(),
            SWITCH.map(|(on, label)| (PluginChoice::Toggle { field: index, on }, label)),
            PluginChoice::Toggle {
                field: index,
                on: *on,
            },
            focus,
            Launcher::choose_in_plugin_form,
            window,
            cx,
        )),
        Control::Text { input, forget } => div()
            .flex()
            .flex_none()
            .flex_wrap()
            .items_end()
            .gap_3()
            .child(field(config.key.clone(), input, window, cx).flex_1())
            .children(forget.as_ref().map(|(forgets, focus)| {
                choices(
                    SharedString::from(format!("Saved {}", config.key)),
                    FORGET.map(|(forgets, label)| {
                        (
                            PluginChoice::Forget {
                                field: index,
                                forgets,
                            },
                            label,
                        )
                    }),
                    PluginChoice::Forget {
                        field: index,
                        forgets: *forgets,
                    },
                    focus,
                    Launcher::choose_in_plugin_form,
                    window,
                    cx,
                )
            })),
    }
}

fn render_buttons(cx: &Context<Launcher>) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_end()
        .gap_2()
        .child(
            button("cancel-plugin", "Cancel", theme::TEXT_MUTED)
                .on_click(cx.listener(|launcher, _, _, cx| launcher.leave_plugin_form(cx))),
        )
        .child(
            button("save-plugin", "Save", theme::ACCENT)
                .on_click(cx.listener(|launcher, _, _, cx| launcher.save_plugin_form(cx))),
        )
}

const fn placeholder(field_type: PluginConfigFieldType) -> &'static str {
    match field_type {
        PluginConfigFieldType::Number => "A number, e.g. 0.8",
        PluginConfigFieldType::StringArray => "Separate with commas",
        PluginConfigFieldType::Object => "A JSON object, e.g. {\"key\": \"value\"}",
        PluginConfigFieldType::String | PluginConfigFieldType::Boolean => "",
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
