use mimir_plugin_rt::EmbeddedPlugin;

macro_rules! bundled {
    ($id:literal) => {
        EmbeddedPlugin::new(
            include_str!(concat!("../../../plugins/", $id, "/mimir-plugin.json")),
            include_str!(concat!("../../../plugins/", $id, "/init.luau")),
        )
    };
}

#[must_use]
pub fn bundled_plugins() -> Vec<EmbeddedPlugin> {
    vec![
        bundled!("auth-none"),
        bundled!("auth-token"),
        bundled!("extractor-web"),
        bundled!("classifier-system1"),
        bundled!("taxonomy-gardener"),
        bundled!("llm-openai"),
    ]
}
