use std::sync::Arc;

use gpui::{Context, Window};
use mimir_protocol::{PluginInfo, UpdatePluginRequest};

use super::super::plugin_form::{PluginChoice, PluginForm};
use super::super::text_input::InputEvent;
use super::{Launcher, Page, Pending};
use crate::recall::{Toast, Tone};
use crate::route::{Route, SettingsSection};
use mimir_cli::error::MimirResult;
use mimir_cli::garden::{CLASSIFIER_PLUGIN, GARDENER_PLUGIN};
use mimir_cli::plugin_settings::{classifier_settings, find_plugin, gardener_settings};

impl Launcher {
    pub(super) fn with_server_plugins(&mut self, pending: Pending, cx: &mut Context<Self>) {
        if let Some(plugins) = self.state.plugins.ready().map(Arc::clone) {
            self.open_pending(pending, &plugins, cx);
            return;
        }
        let fetched = self.recall.fetch_plugins();
        self.set_page(Page::Loading(pending), cx);
        let serial = self.page_serial;
        cx.spawn(async move |this, cx| {
            let fetched = fetched.await;
            let finished = this.update(cx, |this, cx| {
                if this.page_serial != serial {
                    return;
                }
                match fetched {
                    Ok(plugins) => this.open_pending(pending, &plugins, cx),
                    Err(err) => {
                        this.set_page(Page::Browse, cx);
                        this.show_toast(Toast::new(Tone::Error, err.to_string()), cx);
                    }
                }
            });
            if finished.is_err() {
                tracing::debug!("launcher closed before the plugins were loaded");
            }
        })
        .detach();
    }

    fn open_pending(&mut self, pending: Pending, plugins: &[PluginInfo], cx: &mut Context<Self>) {
        let plugin_id = match pending {
            Pending::Classifier => CLASSIFIER_PLUGIN,
            Pending::Gardener | Pending::Garden => GARDENER_PLUGIN,
        };
        let Some(plugin) = find_plugin(plugins, plugin_id) else {
            if matches!(self.page, Page::Loading(_)) {
                self.set_page(Page::Browse, cx);
            }
            let message = format!("This server has no {plugin_id} plugin");
            self.show_toast(Toast::new(Tone::Warning, message), cx);
            return;
        };
        match pending {
            Pending::Classifier => self.show_ai_form(classifier_settings(plugin), cx),
            Pending::Gardener => self.show_gardener_form(gardener_settings(plugin), cx),
            Pending::Garden => self.show_garden(gardener_settings(plugin), cx),
        }
    }

    pub fn toggle_plugin(&mut self, plugin_id: String, enables: bool, cx: &mut Context<Self>) {
        let request = UpdatePluginRequest {
            enabled: Some(enables),
            config: None,
        };
        let updated = self.recall.update_plugin(plugin_id, request);
        cx.spawn(async move |this, cx| {
            let updated = updated.await;
            let finished = this.update(cx, |this, cx| {
                let toast = match updated {
                    Ok(plugin) if plugin.enabled => {
                        Toast::new(Tone::Success, format!("Enabled {}", plugin.name))
                    }
                    Ok(plugin) => Toast::new(Tone::Success, format!("Disabled {}", plugin.name)),
                    Err(err) => Toast::new(Tone::Error, err.to_string()),
                };
                this.show_toast(toast, cx);
            });
            if finished.is_err() {
                tracing::debug!("launcher closed before the plugin was switched");
            }
        })
        .detach();
    }

    pub fn configure_plugin(&mut self, plugin_id: &str, cx: &mut Context<Self>) {
        match plugin_id {
            CLASSIFIER_PLUGIN => self.navigate(Route::Settings(SettingsSection::Classifier), cx),
            GARDENER_PLUGIN => self.navigate(Route::Settings(SettingsSection::Gardener), cx),
            _ => {
                let plugins = self.state.plugins.ready().map(Arc::clone);
                let Some(plugin) = plugins
                    .as_deref()
                    .and_then(|list| find_plugin(list, plugin_id))
                else {
                    return;
                };
                let form = PluginForm::new(plugin, cx);
                for input in form.inputs() {
                    cx.subscribe(&input, |this, _, event, cx| {
                        if let (InputEvent::Edited(_), Page::PluginConfig(form)) =
                            (event, &mut this.page)
                        {
                            form.problem = None;
                            cx.notify();
                        }
                    })
                    .detach();
                }
                self.set_page(Page::PluginConfig(Box::new(form)), cx);
            }
        }
    }

    pub fn choose_in_plugin_form(
        &mut self,
        choice: PluginChoice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Page::PluginConfig(form) = &mut self.page {
            form.choose(choice, window, cx);
            cx.notify();
        }
    }

    pub fn leave_plugin_form(&mut self, cx: &mut Context<Self>) {
        self.navigate(Route::Settings(SettingsSection::Plugins), cx);
    }

    pub fn save_plugin_form(&mut self, cx: &mut Context<Self>) {
        let Page::PluginConfig(form) = &mut self.page else {
            return;
        };
        if form.is_saving {
            return;
        }
        cx.notify();
        let request = match form.request(cx) {
            Ok(request) => request,
            Err(problem) => {
                form.problem = Some(problem);
                return;
            }
        };
        if request
            .config
            .as_ref()
            .is_some_and(serde_json::Map::is_empty)
        {
            let message = format!("Nothing changed in {}", form.name());
            self.leave_plugin_form(cx);
            self.show_toast(Toast::new(Tone::Success, message), cx);
            return;
        }
        form.is_saving = true;
        let updated = self.recall.update_plugin(form.plugin_id.clone(), request);
        let serial = self.page_serial;
        cx.spawn(async move |this, cx| {
            let updated = updated.await;
            let finished = this.update(cx, |this, cx| this.finish_plugin_save(serial, updated, cx));
            if finished.is_err() {
                tracing::debug!("launcher closed before the plugin settings were saved");
            }
        })
        .detach();
    }

    fn finish_plugin_save(
        &mut self,
        serial: u64,
        updated: MimirResult<PluginInfo>,
        cx: &mut Context<Self>,
    ) {
        let is_current = self.page_serial == serial;
        match updated {
            Ok(plugin) => {
                if is_current {
                    self.leave_plugin_form(cx);
                }
                let message = format!("Saved the settings of {}", plugin.name);
                self.show_toast(Toast::new(Tone::Success, message), cx);
            }
            Err(err) => {
                if is_current && let Page::PluginConfig(form) = &mut self.page {
                    form.is_saving = false;
                    form.problem = Some(err.to_string());
                    cx.notify();
                    return;
                }
                let message = format!("The plugin settings were not saved: {err}");
                self.show_toast(Toast::new(Tone::Error, message), cx);
            }
        }
    }
}
