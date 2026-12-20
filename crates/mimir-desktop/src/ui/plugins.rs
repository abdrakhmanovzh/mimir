use std::sync::Arc;

use gpui::{
    Context, Div, FontWeight, ScrollHandle, SharedString, Stateful, div, prelude::*, px, rgb,
};
use mimir_protocol::PluginInfo;

use super::form::{button, frame};
use super::launcher::Launcher;
use super::results::{banner, centered, pill};
use super::scrollbar;
use super::theme;
use crate::garden::{CLASSIFIER_PLUGIN, GARDENER_PLUGIN};
use crate::recall::Loadable;
use crate::route::{Route, SettingsSection};

pub fn render(
    plugins: &Loadable<Arc<Vec<PluginInfo>>>,
    scroll: &ScrollHandle,
    cx: &Context<Launcher>,
) -> Div {
    let body = match plugins {
        Loadable::Empty | Loadable::Loading => centered("Loading..."),
        Loadable::Failed(error) => div().child(banner(theme::DANGER, error.clone().into())),
        Loadable::Ready(plugins) if plugins.is_empty() => centered("No plugins installed"),
        Loadable::Ready(plugins) => scrollbar::overlay(
            div()
                .id("plugins")
                .flex()
                .flex_col()
                .gap_1()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .track_scroll(scroll)
                .children(
                    plugins
                        .iter()
                        .enumerate()
                        .map(|(index, plugin)| row(index, plugin, cx)),
                ),
            scrollbar::vertical("plugins-scrollbar", scroll),
        ),
    };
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
            .child(body),
    )
}

fn row(index: usize, plugin: &PluginInfo, cx: &Context<Launcher>) -> Stateful<Div> {
    let version = format!("v{}", plugin.version);
    let meta = if plugin.id == plugin.name {
        version
    } else {
        format!("{} · {version}", plugin.id)
    };
    let (status, color) = if plugin.enabled {
        ("enabled", theme::TEAL)
    } else {
        ("disabled", theme::TEXT_FAINT)
    };
    let capabilities: Vec<Div> = [
        ("hooks:", &plugin.hooks),
        ("permissions:", &plugin.permissions),
    ]
    .into_iter()
    .filter(|(_, values)| !values.is_empty())
    .map(|(label, values)| capability(label, values))
    .collect();

    div()
        .id(index)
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
                                .child(plugin.name.clone()),
                        )
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_size(px(12.))
                                .text_color(rgb(theme::TEXT_FAINT))
                                .child(meta),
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
                }),
        )
        .children(settings_for(&plugin.id).map(|section| {
            button(
                SharedString::from(format!("configure-{}", plugin.id)),
                "Configure",
                theme::TEXT_MUTED,
            )
            .on_click(cx.listener(move |launcher, _, _, cx| {
                launcher.navigate(Route::Settings(section), cx);
            }))
        }))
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

fn settings_for(plugin_id: &str) -> Option<SettingsSection> {
    match plugin_id {
        CLASSIFIER_PLUGIN => Some(SettingsSection::Classifier),
        GARDENER_PLUGIN => Some(SettingsSection::Gardener),
        _ => None,
    }
}
