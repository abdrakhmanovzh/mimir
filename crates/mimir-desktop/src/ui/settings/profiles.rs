use mimir_cli::profile::ProfileSummary;
use mimir_cli::profile::draft::{AuthKind, ProfileDraft, ProfileKind};
use mimir_platform::ProfileConfig;
use rune::{El, TextEdit, Tx, col, row, spacer, text};

use super::classifier::save_bar;
use super::page_heading;
use crate::recall::Tone;
use crate::route::SettingsSection;
use crate::services::{SaveOutcome, SwitchOutcome};
use crate::ui::icons;
use crate::ui::state::{Looks, Ui};
use crate::ui::theme::{self, COMPACT_HEIGHT, THUMB_INSET, THUMB_RADIUS, THUMB_SIZE};
use crate::ui::widgets::{
    Emphasis, banner, button, icon_button, labeled, link, mark, panel, segment, segments, shelf,
    spinner, status, surfaced, text_field,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Idle,
    Running,
    Passed(String),
    Failed(String),
}

pub struct ProfileForm {
    original: Option<(String, ProfileConfig)>,
    pub kind: ProfileKind,
    pub auth: AuthKind,
    pub name: TextEdit,
    pub url: TextEdit,
    pub token: TextEdit,
    pub token_env: TextEdit,
    pub header_name: TextEdit,
    pub header_env: TextEdit,
    pub bind: TextEdit,
    pub data_dir: TextEdit,
    pub check: Check,
    pub is_saving: bool,
}

impl ProfileForm {
    #[must_use]
    pub fn new(original: Option<(String, ProfileConfig)>) -> Self {
        let draft = original
            .as_ref()
            .map_or_default(|(_, profile)| ProfileDraft::from(profile));
        let name = original.as_ref().map_or_default(|(name, _)| name.clone());
        Self {
            original,
            kind: draft.kind,
            auth: draft.auth,
            name: TextEdit::new(name),
            url: TextEdit::new(draft.url),
            token: TextEdit::new("").secure(),
            token_env: TextEdit::new(draft.token_env),
            header_name: TextEdit::new(draft.header_name),
            header_env: TextEdit::new(draft.header_env),
            bind: TextEdit::new(draft.bind),
            data_dir: TextEdit::new(draft.data_dir),
            check: Check::Idle,
            is_saving: false,
        }
    }

    fn original_name(&self) -> Option<&str> {
        self.original.as_ref().map(|(name, _)| name.as_str())
    }

    fn has_saved_token(&self) -> bool {
        self.original
            .as_ref()
            .is_some_and(|(_, profile)| ProfileDraft::from(profile).auth == AuthKind::Token)
    }

    fn profile(&self) -> Result<ProfileConfig, String> {
        let draft = ProfileDraft {
            kind: self.kind,
            url: self.url.text.clone(),
            auth: self.auth,
            token: self.token.text.clone(),
            token_env: self.token_env.text.clone(),
            header_name: self.header_name.text.clone(),
            header_env: self.header_env.text.clone(),
            bind: self.bind.text.clone(),
            data_dir: self.data_dir.text.clone(),
        };
        draft.into_profile(self.original.as_ref().map(|(_, profile)| profile))
    }
}

impl Ui {
    pub fn refresh_profiles(&mut self) {
        if let Some(live) = &self.live {
            self.profiles = live.profiles.profiles();
        }
        if let Some(pending) = &self.settings.profile_delete
            && !self.profiles.iter().any(|profile| &profile.name == pending)
        {
            self.settings.profile_delete = None;
        }
    }

    pub fn switch_profile(&mut self, name: String) {
        let Some(live) = self.live.clone() else {
            return;
        };
        if name == self.recall.profile || self.switching_to.is_some() {
            return;
        }
        self.switching_to = Some(name.clone());
        let profiles = live.profiles.clone();
        let target = name.clone();
        live.then(
            async move { profiles.switch(target).await },
            move |ui, switched, _| {
                ui.switching_to = None;
                match switched {
                    Ok(SwitchOutcome::Switched) => {
                        ui.notify(Tone::Success, format!("Switched to {name}"));
                    }
                    Ok(SwitchOutcome::NotPersisted(reason)) => ui.notify(
                        Tone::Warning,
                        format!("Switched to {name}, but it was not remembered: {reason}"),
                    ),
                    Err(err) => ui.notify(Tone::Error, err.to_string()),
                }
            },
        );
    }

    pub fn delete_profile(&mut self, name: String) {
        let Some(live) = self.live.clone() else {
            return;
        };
        if self.profiles.len() <= 1 {
            self.notify(
                Tone::Warning,
                format!("{name} is your only profile, so it cannot be deleted"),
            );
            return;
        }
        if self.settings.profile_delete.as_ref() != Some(&name) {
            self.settings.profile_delete = Some(name);
            return;
        }
        self.settings.profile_delete = None;
        let was_active = name == self.recall.profile;
        let profiles = live.profiles.clone();
        let target = name.clone();
        live.then(
            async move { profiles.remove(target).await },
            move |ui, removed, _| {
                ui.refresh_profiles();
                match removed {
                    Ok(active) if was_active => {
                        ui.notify(Tone::Success, format!("Deleted {name}, now using {active}"));
                    }
                    Ok(_) => ui.notify(Tone::Success, format!("Deleted {name}")),
                    Err(err) => ui.notify(Tone::Error, err.to_string()),
                }
            },
        );
    }

    pub fn add_profile(&mut self, tx: &mut Tx) {
        self.settings.profile_delete = None;
        self.settings.profile_form = Some(ProfileForm::new(None));
        tx.focus_when_shown("profile-name", false);
    }

    pub fn edit_profile(&mut self, name: &str, tx: &mut Tx) {
        let Some(live) = &self.live else {
            return;
        };
        if let Some(profile) = live.profiles.get(name) {
            self.settings.profile_delete = None;
            self.settings.profile_form = Some(ProfileForm::new(Some((name.to_string(), profile))));
            tx.focus_when_shown("profile-name", false);
        }
    }

    pub fn leave_profile_form(&mut self) {
        self.settings.profile_form = None;
    }

    pub fn test_profile(&mut self) {
        let (Some(form), Some(live)) = (&mut self.settings.profile_form, self.live.clone()) else {
            return;
        };
        if form.check == Check::Running {
            return;
        }
        let profile = match form.profile() {
            Ok(profile) => profile,
            Err(message) => {
                form.check = Check::Failed(message);
                return;
            }
        };
        form.check = Check::Running;
        let profiles = live.profiles.clone();
        live.then(
            async move { profiles.test_connection(profile).await },
            |ui, checked, _| {
                let Some(form) = &mut ui.settings.profile_form else {
                    return;
                };
                if form.check != Check::Running {
                    return;
                }
                form.check = match checked {
                    Ok(check) => Check::Passed(format!(
                        "Connected to mimir-server {}, signed in as {} through {}",
                        check.server_version, check.actor_id, check.auth_plugin
                    )),
                    Err(err) => Check::Failed(err.to_string()),
                };
            },
        );
    }

    pub fn save_profile(&mut self) {
        let (Some(form), Some(live)) = (&mut self.settings.profile_form, self.live.clone()) else {
            return;
        };
        if form.is_saving {
            return;
        }
        let profile = match form.profile() {
            Ok(profile) => profile,
            Err(message) => {
                form.check = Check::Failed(message);
                return;
            }
        };
        let name = form.name.text.trim().to_string();
        let original = form.original_name().map(str::to_string);
        let is_running = original.as_ref() == Some(&self.recall.profile);
        let activates = original.is_none() || is_running;
        form.is_saving = true;
        form.check = Check::Idle;
        let profiles = live.profiles.clone();
        let saved_name = name.clone();
        live.then(
            async move {
                profiles
                    .upsert(original, saved_name, profile, activates)
                    .await
            },
            move |ui, outcome, _| {
                ui.refresh_profiles();
                match outcome {
                    Err(err) => match &mut ui.settings.profile_form {
                        Some(form) => {
                            form.is_saving = false;
                            form.check = Check::Failed(err.to_string());
                        }
                        None => ui.notify(Tone::Error, format!("{name} was not saved: {err}")),
                    },
                    Ok(SaveOutcome::Activated) => {
                        ui.settings.profile_form = None;
                        let message = if is_running {
                            format!("Saved {name}")
                        } else {
                            format!("Saved and switched to {name}")
                        };
                        ui.notify(Tone::Success, message);
                    }
                    Ok(SaveOutcome::Unusable(reason)) => {
                        ui.settings.profile_form = None;
                        ui.notify(
                            Tone::Warning,
                            format!("Saved {name}, but it cannot connect: {reason}"),
                        );
                    }
                    Ok(SaveOutcome::Saved) => {
                        ui.settings.profile_form = None;
                        ui.notify(Tone::Success, format!("Saved {name}"));
                    }
                }
            },
        );
    }
}

const fn form_of(ui: &mut Ui) -> Option<&mut ProfileForm> {
    ui.settings.profile_form.as_mut()
}

fn profile_details(l: &Looks, profile: &ProfileSummary) -> El {
    let t = &l.theme;
    let mut title = row().gap(10.0).items_baseline().child(
        text(profile.name.clone())
            .font(theme::title(14.5))
            .color(t.ink)
            .truncate()
            .shrink(),
    );
    title = title.child(
        text(if profile.mode == "local" {
            "On this machine"
        } else {
            "Remote"
        })
        .font(theme::meta())
        .color(t.soft),
    );
    col()
        .grow(1.0)
        .shrink()
        .min_w(0.0)
        .gap(1.0)
        .child(title)
        .child(
            row()
                .w_full()
                .gap(14.0)
                .child(
                    text(profile.url.clone())
                        .font(theme::meta())
                        .color(t.faint)
                        .truncate()
                        .shrink(),
                )
                .child(
                    text(profile.auth.clone())
                        .font(theme::meta())
                        .color(t.faint)
                        .truncate()
                        .shrink_by(2.0),
                ),
        )
}

fn profile_row(ui: &Ui, l: &Looks, profile: &ProfileSummary) -> El {
    let t = &l.theme;
    let name = profile.name.clone();
    let is_active = profile.name == ui.recall.profile;
    let is_switching = ui.switching_to.as_ref() == Some(&profile.name);
    let is_doomed = ui.settings.profile_delete.as_ref() == Some(&profile.name);
    let details = profile_details(l, profile);
    let mut actions = row().gap(4.0).center_y();
    if is_switching {
        actions = actions.child(spinner(l, 13.0).mr(8.0));
    } else if is_active {
        actions = actions.child(status(l, "In use", t.success).mr(10.0));
    } else {
        let target = name.clone();
        actions = actions.child(
            link(l, &format!("profile-use-{name}"), "Use")
                .on_press(move |ui: &mut Ui| ui.switch_profile(target.clone())),
        );
    }
    let target = name.clone();
    actions = actions.child(
        link(l, &format!("profile-edit-{name}"), "Edit")
            .on_press(move |ui: &mut Ui, tx: &mut Tx| ui.edit_profile(&target, tx)),
    );
    let target = name.clone();
    actions = actions.child(if is_doomed {
        button(
            l,
            &format!("profile-delete-{name}"),
            "Delete for good",
            Emphasis::Danger,
        )
        .h(COMPACT_HEIGHT)
        .on_press(move |ui: &mut Ui| ui.delete_profile(target.clone()))
    } else {
        icon_button(
            l,
            &format!("profile-delete-{name}"),
            &icons::TRASH,
            "Delete",
        )
        .on_press(move |ui: &mut Ui| ui.delete_profile(target.clone()))
    });
    surfaced(row(), &t.card)
        .key(format!("profile-{name}"))
        .w_full()
        .padding(THUMB_INSET)
        .pr(15.0)
        .gap(14.0)
        .center_y()
        .child(
            row()
                .size(THUMB_SIZE, THUMB_SIZE)
                .center()
                .radius(THUMB_RADIUS)
                .fill(t.sunken)
                .child(if is_active {
                    mark(t.ink, t.accent, 22.0)
                } else {
                    mark(t.faint, t.faint, 22.0)
                }),
        )
        .child(details)
        .child(actions)
}

fn list(ui: &Ui, l: &Looks) -> El {
    let mut page = col().w_full().gap(20.0).child(
        row()
            .w_full()
            .gap(16.0)
            .center_y()
            .child(
                page_heading(l, SettingsSection::Profiles)
                    .grow(1.0)
                    .shrink(),
            )
            .child(
                button(l, "profile-add", "Add profile", Emphasis::Quiet)
                    .on_press(|ui: &mut Ui, tx: &mut Tx| ui.add_profile(tx)),
            ),
    );
    if ui.settings.profile_delete.is_some() {
        page = page.child(banner(
            l,
            l.theme.danger,
            "Press delete again to remove the profile. Its server and data are not touched.",
        ));
    }
    page.child(shelf(
        ui.profiles
            .iter()
            .map(|profile| profile_row(ui, l, profile)),
    ))
}

fn local_fields(l: &Looks, form: &ProfileForm, page: El) -> El {
    page.child(labeled(
        l,
        "Bind address",
        Some("blank uses the default"),
        text_field(l, "profile-bind", &form.bind, "127.0.0.1:7420", |ui| {
            form_of(ui).map(|form| &mut form.bind)
        }),
    ))
    .child(labeled(
        l,
        "Data directory",
        Some("blank uses the default"),
        text_field(
            l,
            "profile-data-dir",
            &form.data_dir,
            "/home/you/.local/share/mimir",
            |ui| form_of(ui).map(|form| &mut form.data_dir),
        ),
    ))
}

fn auth_fields(l: &Looks, form: &ProfileForm, mut page: El) -> El {
    match form.auth {
        AuthKind::None => {}
        AuthKind::Token => {
            let hint = if form.has_saved_token() {
                "Saved (leave blank to keep)"
            } else {
                "Paste the access token"
            };
            page = page.child(labeled(
                l,
                "Access token",
                None,
                text_field(l, "profile-token", &form.token, hint, |ui| {
                    form_of(ui).map(|form| &mut form.token)
                }),
            ));
        }
        AuthKind::TokenEnv => {
            page = page.child(labeled(
                l,
                "Environment variable",
                Some("holds the token"),
                text_field(
                    l,
                    "profile-token-env",
                    &form.token_env,
                    "MIMIR_TOKEN",
                    |ui| form_of(ui).map(|form| &mut form.token_env),
                ),
            ));
        }
        AuthKind::HeaderEnv => {
            page = page
                .child(labeled(
                    l,
                    "Header name",
                    None,
                    text_field(
                        l,
                        "profile-header-name",
                        &form.header_name,
                        "X-Api-Key",
                        |ui| form_of(ui).map(|form| &mut form.header_name),
                    ),
                ))
                .child(labeled(
                    l,
                    "Environment variable",
                    Some("holds the header value"),
                    text_field(
                        l,
                        "profile-header-env",
                        &form.header_env,
                        "MIMIR_HEADER",
                        |ui| form_of(ui).map(|form| &mut form.header_env),
                    ),
                ));
        }
    }
    page
}

fn remote_fields(l: &Looks, form: &ProfileForm, mut page: El) -> El {
    page = page.child(labeled(
        l,
        "Server URL",
        None,
        text_field(
            l,
            "profile-url",
            &form.url,
            "https://mimir.example.com",
            |ui| form_of(ui).map(|form| &mut form.url),
        ),
    ));
    let auths = [
        (AuthKind::None, "None"),
        (AuthKind::Token, "Access token"),
        (AuthKind::TokenEnv, "Token from environment"),
        (AuthKind::HeaderEnv, "Custom header"),
    ]
    .map(|(auth, name)| {
        segment(l, &format!("profile-auth-{name}"), name, form.auth == auth).on_press(
            move |ui: &mut Ui| {
                if let Some(form) = form_of(ui) {
                    form.auth = auth;
                    form.check = Check::Idle;
                }
            },
        )
    });
    page = page.child(labeled(l, "Sign-in", None, segments(l, auths)));
    auth_fields(l, form, page)
}

fn form_view(l: &Looks, form: &ProfileForm) -> El {
    let t = &l.theme;
    let title = form
        .original_name()
        .map_or_else(|| "New profile".to_string(), |name| format!("Edit {name}"));
    let mut page = col().w_full().gap(20.0).child(
        row()
            .w_full()
            .gap(8.0)
            .center_y()
            .child(
                icon_button(l, "profile-back", &icons::BACK, "Back to profiles")
                    .on_press(|ui: &mut Ui| ui.leave_profile_form()),
            )
            .child(text(title).font(theme::display(20.0)).color(t.ink)),
    );
    match &form.check {
        Check::Idle => {}
        Check::Running => {
            page = page.child(
                row().gap(9.0).center_y().child(spinner(l, 14.0)).child(
                    text("Testing the connection…")
                        .font(theme::ui(13.0, 400.0))
                        .color(t.soft),
                ),
            );
        }
        Check::Passed(message) => page = page.child(banner(l, t.success, message)),
        Check::Failed(message) => page = page.child(banner(l, t.danger, message)),
    }
    let mut fields = panel(l, []).child(labeled(
        l,
        "Name",
        None,
        text_field(l, "profile-name", &form.name, "home, work, studio", |ui| {
            form_of(ui).map(|form| &mut form.name)
        }),
    ));
    let kinds = [
        (ProfileKind::Remote, "Remote server"),
        (ProfileKind::Local, "On this machine"),
    ]
    .map(|(kind, name)| {
        segment(l, &format!("profile-kind-{name}"), name, form.kind == kind).on_press(
            move |ui: &mut Ui| {
                if let Some(form) = form_of(ui) {
                    form.kind = kind;
                    form.check = Check::Idle;
                }
            },
        )
    });
    fields = fields.child(labeled(l, "Kind", None, segments(l, kinds)));
    fields = match form.kind {
        ProfileKind::Local => local_fields(l, form, fields),
        ProfileKind::Remote => remote_fields(l, form, fields),
    };
    page.child(fields)
        .child(save_bar(
            l,
            form.is_saving,
            [
                button(l, "profile-cancel", "Cancel", Emphasis::Ghost)
                    .on_press(|ui: &mut Ui| ui.leave_profile_form()),
                button(l, "profile-test", "Test connection", Emphasis::Quiet)
                    .on_press(|ui: &mut Ui| ui.test_profile()),
                button(l, "profile-save", "Save", Emphasis::Primary)
                    .on_press(|ui: &mut Ui| ui.save_profile()),
            ],
        ))
        .child(row().child(spacer()))
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks) -> El {
    match &ui.settings.profile_form {
        Some(form) => form_view(l, form),
        None => list(ui, l),
    }
}
