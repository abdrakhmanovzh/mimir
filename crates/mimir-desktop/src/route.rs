#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Browse,
    Trash,
    Settings(SettingsSection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Classifier,
    Profiles,
    Gardener,
    Plugins,
}

impl SettingsSection {
    pub const ALL: [Self; 4] = [
        Self::Classifier,
        Self::Profiles,
        Self::Gardener,
        Self::Plugins,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Classifier => "Auto-tagging",
            Self::Profiles => "Profiles",
            Self::Gardener => "Gardener",
            Self::Plugins => "Plugins",
        }
    }
}
