use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, FontWeight, ScrollHandle, SharedString, Stateful, div, prelude::*,
    px, rgb,
};
use mimir_protocol::PluginInfo;

use super::form::{button, frame};
use super::launcher::Launcher;
use super::results::{banner, pill};
use super::scrollbar;
use super::theme;
use crate::plugins::ClientPluginStatus;
use crate::recall::Loadable;
use mimir_cli::garden::{CLASSIFIER_PLUGIN, GARDENER_PLUGIN};

const AUTH_HOOK: &str = "auth.resolve";

struct Summary<'a> {
    key: String,
    name: &'a str,
    meta: String,
    status: (&'static str, u32),
    hooks: &'a [String],
    permissions: &'a [String],
    error: Option<&'a str>,
}

pub fn render(
    plugins: &Loadable<Arc<Vec<PluginInfo>>>,
    client_plugins: &[ClientPluginStatus],
    scroll: &ScrollHandle,
    cx: &Context<Launcher>,
) -> Div {
    let server: Vec<AnyElement> = match plugins {
        Loadable::Empty | Loadable::Loading => vec![note("Loading...").into_any_element()],
        Loadable::Failed(error) => {
            vec![banner(theme::DANGER, error.clone().into()).into_any_element()]
        }
        Loadable::Ready(plugins) if plugins.is_empty() => {
            vec![note("No server plugins installed").into_any_element()]
        }
        Loadable::Ready(plugins) => plugins
            .iter()
            .map(|plugin| server_row(plugin, cx).into_any_element())
            .collect(),
    };
    let client: Vec<AnyElement> = if client_plugins.is_empty() {
        vec![note("No client plugins installed").into_any_element()]
    } else {
        client_plugins
            .iter()
            .map(|plugin| client_row(plugin).into_any_element())
            .collect()
    };
    let list = scrollbar::overlay(
        div()
            .id("plugins")
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(scroll)
            .child(section_title("Server plugins"))
            .children(server)
            .child(section_title("Client plugins").pt_3())
            .children(client),
        scrollbar::vertical("plugins-scrollbar", scroll),
    );
    frame(
        div()
            .flex()
            .flex_col()
            .size_full()
            .gap_3()
            .child(
                div().flex().flex_none().justify_end().child(
                    button("refresh-plugins", "Refresh", theme::TEXT_MUTED)
                        .on_click(cx.listener(|launcher, _, _, _| launcher.reload_plugins())),
                ),
            )
            .child(list),
    )
}

fn section_title(title: &'static str) -> Div {
    div()
        .flex_none()
        .px_3()
        .text_size(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(rgb(theme::TEXT_FAINT))
        .child(title)
}

fn note(message: &'static str) -> Div {
    div()
        .flex_none()
        .px_3()
        .py_2()
        .text_size(px(12.))
        .text_color(rgb(theme::TEXT_FAINT))
        .child(message)
}

fn meta(id: &str, name: &str, version: &str) -> String {
    let version = (!version.is_empty()).then(|| format!("v{version}"));
    match (id == name, version) {
        (true, Some(version)) => version,
        (true, None) => String::new(),
        (false, Some(version)) => format!("{id} · {version}"),
        (false, None) => id.to_string(),
    }
}

fn server_row(plugin: &PluginInfo, cx: &Context<Launcher>) -> Stateful<Div> {
    let status = if plugin.enabled {
        ("enabled", theme::TEAL)
    } else {
        ("disabled", theme::TEXT_FAINT)
    };
    let summary = Summary {
        key: format!("server-{}", plugin.id),
        name: &plugin.name,
        meta: meta(&plugin.id, &plugin.name, &plugin.version),
        status,
        hooks: &plugin.hooks,
        permissions: &plugin.permissions,
        error: None,
    };
    let can_switch = !plugin.hooks.iter().any(|hook| hook == AUTH_HOOK);
    let can_configure = matches!(plugin.id.as_str(), CLASSIFIER_PLUGIN | GARDENER_PLUGIN)
        || !plugin.config_schema.is_empty();
    let (switch_id, enables) = (plugin.id.clone(), !plugin.enabled);
    let settings_id = plugin.id.clone();
    row(summary)
        .children(can_switch.then(|| {
            let label = if enables { "Enable" } else { "Disable" };
            button(
                SharedString::from(format!("toggle-{}", plugin.id)),
                label,
                theme::TEXT_MUTED,
            )
            .on_click(cx.listener(move |launcher, _, _, cx| {
                launcher.toggle_plugin(switch_id.clone(), enables, cx);
            }))
        }))
        .children(can_configure.then(|| {
            button(
                SharedString::from(format!("configure-{}", plugin.id)),
                "Configure",
                theme::TEXT_MUTED,
            )
            .on_click(cx.listener(move |launcher, _, _, cx| {
                launcher.configure_plugin(&settings_id, cx);
            }))
        }))
}

fn client_row(plugin: &ClientPluginStatus) -> Stateful<Div> {
    let status = match (&plugin.error, plugin.enabled) {
        (Some(_), _) => ("failed", theme::DANGER),
        (None, true) => ("enabled", theme::TEAL),
        (None, false) => ("disabled", theme::TEXT_FAINT),
    };
    row(Summary {
        key: format!("client-{}", plugin.id),
        name: &plugin.name,
        meta: meta(&plugin.id, &plugin.name, &plugin.version),
        status,
        hooks: &plugin.hooks,
        permissions: &plugin.permissions,
        error: plugin.error.as_deref(),
    })
}

fn row(summary: Summary<'_>) -> Stateful<Div> {
    let (status, color) = summary.status;
    let capabilities: Vec<Div> = [
        ("hooks:", summary.hooks),
        ("permissions:", summary.permissions),
    ]
    .into_iter()
    .filter(|(_, values)| !values.is_empty())
    .map(|(label, values)| capability(label, values))
    .collect();

    div()
        .id(SharedString::from(summary.key))
        .flex()
        .flex_none()
        .items_center()
        .gap_3()
        .px_3()
        .py_2()
        .rounded(px(theme::RADIUS))
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .min_w_0()
                        .child(
                            div()
                                .flex_none()
                                .max_w(px(220.))
                                .truncate()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(rgb(theme::TEXT))
                                .child(summary.name.to_string()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(theme::TEXT_FAINT))
                                .child(summary.meta),
                        )
                        .child(pill(color, status)),
                )
                .when(!capabilities.is_empty(), |details| {
                    details.child(
                        div()
                            .flex()
                            .gap_3()
                            .min_w_0()
                            .text_size(px(12.))
                            .children(capabilities),
                    )
                })
                .children(summary.error.map(|error| {
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(px(12.))
                        .text_color(rgb(theme::DANGER))
                        .child(error.to_string())
                })),
        )
}

fn capability(label: &'static str, values: &[String]) -> Div {
    div()
        .flex()
        .gap_1()
        .min_w_0()
        .child(
            div()
                .flex_none()
                .text_color(rgb(theme::TEXT_FAINT))
                .child(label),
        )
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_color(rgb(theme::TEXT_MUTED))
                .child(values.join(", ")),
        )
}
