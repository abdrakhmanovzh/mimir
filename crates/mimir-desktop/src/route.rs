#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    Browse,
    Trash,
    Garden,
    Settings(SettingsSection),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsSection {
    Classifier,
    Profiles,
    Gardener,
}

impl SettingsSection {
    pub const ALL: [Self; 3] = [Self::Classifier, Self::Profiles, Self::Gardener];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Classifier => "Classifier",
            Self::Profiles => "Profiles",
            Self::Gardener => "Gardener",
        }
    }
}
