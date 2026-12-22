use mimir_cli::ai::SavedKey;
use mimir_cli::ai::draft::KeyKind;
use mimir_cli::error::MimirResult;
use mimir_cli::garden::draft::GardenerDraft;
use mimir_cli::garden::{
    ApplyReport, GARDENER_PRESETS, GardenProposal, GardenSelection, GardenTarget, GardenerPreset,
    NOTHING_TO_SUGGEST, Suggestion, apply_proposal, counted, matching_gardener_preset,
};
use mimir_cli::plugin_settings::{
    CLASSIFIER_PLUGIN, GARDENER_PLUGIN, SavedClassifier, SavedGardener, SettingsChange,
    classifier_settings, find_plugin, gardener_request, gardener_settings, missing_plugin,
    validate_gardener,
};
use mimir_platform::GardenerSettings;
use mimir_protocol::{PluginInfo, UpdatePluginRequest};
use rune::{El, TextEdit, col, row, spacer, text};
use rune_kit::Switch;

use super::classifier::{key_fields, save_bar};
use super::{page_heading, part, plugins_gate, waiting};
use crate::recall::{ConnectionStatus, RecallHandle, Tone};
use crate::route::{Route, SettingsSection};
use crate::ui::icons;
use crate::ui::state::{Looks, Ui};
use crate::ui::theme::{self, KEY_RADIUS, RING_WIDTH, SHEET_INSET};
use crate::ui::widgets::{
    Emphasis, banner, button, glyph, labeled, panel, pressable, segment, segments, shelf, spinner,
    surfaced, text_field, toggle_row,
};

pub struct GardenerForm {
    saved: SavedGardener,
    pub enabled: bool,
    pub key: KeyKind,
    pub base_url: TextEdit,
    pub model: TextEdit,
    pub max_items: TextEdit,
    pub api_key: TextEdit,
    pub api_key_env: TextEdit,
    pub problem: Option<String>,
    pub is_saving: bool,
}

impl GardenerForm {
    #[must_use]
    pub fn new(saved: SavedGardener) -> Self {
        let draft = GardenerDraft::from(&saved);
        Self {
            saved,
            enabled: draft.enabled,
            key: draft.key,
            base_url: TextEdit::new(draft.base_url),
            model: TextEdit::new(draft.model),
            max_items: TextEdit::new(draft.max_items),
            api_key: TextEdit::new("").secure(),
            api_key_env: TextEdit::new(draft.api_key_env),
            problem: None,
            is_saving: false,
        }
    }

    fn draft(&self) -> GardenerDraft {
        GardenerDraft {
            enabled: self.enabled,
            base_url: self.base_url.text.clone(),
            model: self.model.text.clone(),
            max_items: self.max_items.text.clone(),
            key: self.key,
            api_key: self.api_key.text.clone(),
            api_key_env: self.api_key_env.text.clone(),
        }
    }

    fn provider(&self) -> Option<GardenerPreset> {
        matching_gardener_preset(&self.base_url.text)
    }

    pub fn choose_provider(&mut self, provider: Option<GardenerPreset>) {
        let mut draft = self.draft();
        draft.choose_provider(provider, &self.saved);
        self.base_url.replace_text(draft.base_url);
        self.model.replace_text(draft.model);
        self.api_key.replace_text(draft.api_key);
        self.key = draft.key;
        self.problem = None;
    }

    fn is_ready_to_run(&self) -> bool {
        self.saved.settings.enabled && self.draft() == GardenerDraft::from(&self.saved)
    }

    fn change(&self, runs: bool) -> Result<SettingsChange<GardenerSettings>, String> {
        let mut draft = self.draft();
        draft.enabled |= runs;
        let change = draft.into_change(&self.saved)?;
        validate_gardener(&change.settings)?;
        Ok(change)
    }
}

pub struct Review {
    pub proposal: GardenProposal,
    pub selection: GardenSelection,
    pub is_applying: bool,
    pub problem: Option<String>,
}

#[derive(Default)]
pub enum Garden {
    #[default]
    Idle,
    Analyzing,
    Failed(String),
    Ready(Box<Review>),
}

struct DeskGarden(RecallHandle);

impl GardenTarget for DeskGarden {
    async fn taxonomy(&mut self) -> MimirResult<SavedClassifier> {
        let plugins = self.0.fetch_plugins().await?;
        find_plugin(&plugins, CLASSIFIER_PLUGIN)
            .map(classifier_settings)
            .ok_or_else(|| missing_plugin(CLASSIFIER_PLUGIN))
    }

    async fn update_classifier(&mut self, request: UpdatePluginRequest) -> MimirResult<PluginInfo> {
        self.0
            .update_plugin(CLASSIFIER_PLUGIN.to_string(), request)
            .await
    }

    async fn create_collections(&mut self, names: Vec<String>) -> MimirResult<usize> {
        self.0.garden_apply_collections(names).await
    }

    async fn reprocess(&mut self, item_ids: Vec<String>) -> MimirResult<usize> {
        self.0.reprocess_items(item_ids).await
    }
}

impl Ui {
    pub fn save_gardener(&mut self, runs: bool) {
        let (Some(form), Some(live)) = (&mut self.settings.gardener, self.live.clone()) else {
            return;
        };
        if form.is_saving {
            return;
        }
        if runs && form.is_ready_to_run() {
            self.start_garden_review();
            return;
        }
        let change = match form.change(runs) {
            Ok(change) => change,
            Err(problem) => {
                form.problem = Some(problem);
                return;
            }
        };
        form.is_saving = true;
        form.problem = None;
        let updated = live
            .recall
            .update_plugin(GARDENER_PLUGIN.to_string(), gardener_request(&change));
        live.then(updated, move |ui, updated, _| match updated {
            Ok(plugin) => {
                ui.settings.gardener = Some(GardenerForm::new(gardener_settings(&plugin)));
                let state = if plugin.enabled { "on" } else { "off" };
                ui.notify(Tone::Success, format!("The gardener is {state}"));
                if runs && plugin.enabled {
                    ui.start_garden_review();
                }
            }
            Err(err) => match &mut ui.settings.gardener {
                Some(form) => {
                    form.is_saving = false;
                    form.problem = Some(err.to_string());
                }
                None => ui.notify(
                    Tone::Error,
                    format!("The gardener settings were not saved: {err}"),
                ),
            },
        });
    }

    pub fn start_garden_review(&mut self) {
        let Some(live) = self.live.clone() else {
            return;
        };
        let is_busy = match &self.settings.garden {
            Garden::Analyzing => true,
            Garden::Ready(review) => review.is_applying,
            Garden::Idle | Garden::Failed(_) => false,
        };
        if is_busy {
            return;
        }
        if let ConnectionStatus::Error(reason) = &self.recall.connection {
            self.settings.garden = Garden::Failed(reason.clone());
            return;
        }
        self.settings.garden = Garden::Analyzing;
        live.then(live.recall.garden_propose(), |ui, proposed, _| {
            if !matches!(ui.settings.garden, Garden::Analyzing) {
                return;
            }
            ui.settings.garden = match proposed {
                Ok(proposal) => Garden::Ready(Box::new(Review {
                    selection: GardenSelection::all(&proposal),
                    proposal,
                    is_applying: false,
                    problem: None,
                })),
                Err(err) => Garden::Failed(err.to_string()),
            };
        });
    }

    pub fn fail_garden_review(&mut self, reason: &str) {
        if matches!(self.settings.garden, Garden::Analyzing) {
            self.settings.garden = Garden::Failed(reason.to_string());
        }
    }

    pub fn toggle_suggestion(&mut self, suggestion: Suggestion) {
        if let Garden::Ready(review) = &mut self.settings.garden
            && !review.is_applying
        {
            review.selection.toggle(suggestion);
        }
    }

    pub fn apply_garden(&mut self, reprocesses: bool) {
        let Some(live) = self.live.clone() else {
            return;
        };
        let Garden::Ready(review) = &mut self.settings.garden else {
            return;
        };
        if review.is_applying {
            return;
        }
        let accepted = review.selection.accepted(&review.proposal);
        if accepted.is_empty() {
            self.notify(Tone::Warning, "Nothing is selected");
            return;
        }
        review.is_applying = true;
        review.problem = None;
        let mut target = DeskGarden(live.recall.clone());
        let applied = async move { apply_proposal(&accepted, reprocesses, &mut target).await };
        live.then(applied, |ui, applied, _| match applied {
            Ok(report) => {
                ui.settings.garden = Garden::Idle;
                ui.settings.classifier = None;
                ui.ensure_forms();
                let (tone, message) = applied_message(&report);
                ui.notify(tone, message);
            }
            Err(err) => {
                let message = format!("Not everything was applied: {err}");
                match &mut ui.settings.garden {
                    Garden::Ready(review) => {
                        review.is_applying = false;
                        review.problem = Some(message);
                    }
                    _ => ui.notify(Tone::Error, message),
                }
            }
        });
    }

    pub fn open_garden(&mut self, tx: &mut rune::Tx) {
        self.navigate(Route::Settings(SettingsSection::Gardener), tx);
        let is_enabled = self
            .settings
            .gardener
            .as_ref()
            .is_some_and(|form| form.saved.settings.enabled);
        if is_enabled && matches!(self.settings.garden, Garden::Idle) {
            self.start_garden_review();
        }
    }
}

fn applied_message(report: &ApplyReport) -> (Tone, String) {
    if report.notices.is_empty() {
        return (Tone::Success, report.summary());
    }
    let notices = report.notices.join(". ");
    (Tone::Warning, format!("{}. {notices}", report.summary()))
}

const fn form_of(ui: &mut Ui) -> Option<&mut GardenerForm> {
    ui.settings.gardener.as_mut()
}

struct Entry<'a> {
    suggestion: Suggestion,
    kind: &'static str,
    name: &'a str,
    reason: &'a str,
    details: Vec<(&'static str, &'a str)>,
    matches: Option<usize>,
}

fn entries(proposal: &GardenProposal) -> Vec<Entry<'_>> {
    let new_tags = proposal
        .new_tags
        .iter()
        .enumerate()
        .map(|(index, tag)| Entry {
            suggestion: Suggestion::NewTag(index),
            kind: "New tag",
            name: &tag.name,
            reason: &tag.reason,
            details: vec![
                ("Fits when", tag.true_description.as_str()),
                ("Not when", tag.false_description.as_str()),
            ],
            matches: Some(tag.matching_item_ids.len()),
        });
    let improved = proposal
        .improved_tags
        .iter()
        .enumerate()
        .map(|(index, tag)| Entry {
            suggestion: Suggestion::ImprovedTag(index),
            kind: "Sharper tag",
            name: &tag.name,
            reason: &tag.reason,
            details: vec![
                ("Fits when", tag.true_description.as_str()),
                ("Not when", tag.false_description.as_str()),
            ],
            matches: None,
        });
    let collections = proposal
        .new_collections
        .iter()
        .enumerate()
        .map(|(index, collection)| Entry {
            suggestion: Suggestion::NewCollection(index),
            kind: "New collection",
            name: &collection.name,
            reason: &collection.reason,
            details: Vec::new(),
            matches: Some(collection.matching_item_ids.len()),
        });
    new_tags.chain(improved).chain(collections).collect()
}

fn suggestion_row(l: &Looks, entry: &Entry<'_>, is_chosen: bool, index: usize) -> El {
    let t = &l.theme;
    let suggestion = entry.suggestion;
    let mark = if is_chosen {
        row()
            .size(18.0, 18.0)
            .mt(1.0)
            .center()
            .radius(KEY_RADIUS)
            .fill(t.accent)
            .child(glyph(&icons::CHECK, 12.0, t.on_accent))
    } else {
        row()
            .size(18.0, 18.0)
            .mt(1.0)
            .radius(KEY_RADIUS)
            .border(1.0, t.line_strong)
    };
    let mut heading = row()
        .w_full()
        .gap(10.0)
        .items_baseline()
        .child(
            text(entry.name)
                .font(theme::title(14.5))
                .color(if is_chosen { t.ink } else { t.soft })
                .truncate()
                .shrink(),
        )
        .child(text(entry.kind).font(theme::meta()).color(t.soft));
    if let Some(matches) = entry.matches.filter(|count| *count > 0) {
        heading = heading.child(
            text(counted(matches, "item"))
                .font(theme::meta())
                .color(t.faint),
        );
    }
    let mut body = col().grow(1.0).shrink().min_w(0.0).gap(6.0).child(heading);
    if !entry.reason.trim().is_empty() {
        body = body.child(
            text(entry.reason)
                .font(theme::ui(13.0, 400.0).lh(19.5))
                .color(t.soft)
                .wrap(),
        );
    }
    for (name, detail) in &entry.details {
        if detail.trim().is_empty() {
            continue;
        }
        body = body.child(
            row()
                .w_full()
                .gap(10.0)
                .child(
                    text(*name)
                        .font(theme::ui(12.0, 500.0))
                        .color(t.faint)
                        .w(68.0),
                )
                .child(
                    text(*detail)
                        .font(theme::ui(12.5, 400.0))
                        .color(t.soft)
                        .wrap()
                        .grow(1.0)
                        .shrink(),
                ),
        );
    }
    surfaced(pressable(row(), entry.name), &t.card)
        .key(format!("suggestion-{index}"))
        .w_full()
        .px(18.0)
        .py(16.0)
        .gap(14.0)
        .items_start()
        .hover_fill(t.card.hover)
        .hover_border(t.line_strong)
        .focus_ring(RING_WIDTH, 0.0, t.ring())
        .child(mark)
        .child(body)
        .on_press(move |ui: &mut Ui| ui.toggle_suggestion(suggestion))
}

fn review_heading(l: &Looks, title: Option<&str>, detail: String) -> El {
    let t = &l.theme;
    col()
        .w_full()
        .gap(4.0)
        .pt(if title.is_some() { SHEET_INSET } else { 0.0 })
        .children(title.map(|title| text(title).font(theme::title(15.0)).color(t.ink)))
        .child(
            text(detail)
                .font(theme::ui(14.0, 400.0).lh(21.0))
                .color(t.soft)
                .wrap(),
        )
}

fn run_button(l: &Looks, name: &str) -> El {
    button(l, "garden-run", name, Emphasis::Primary).on_press(|ui: &mut Ui| ui.save_gardener(true))
}

fn ready(l: &Looks, review: &Review) -> Vec<El> {
    let t = &l.theme;
    let proposal = &review.proposal;
    let summary = format!(
        "{} read {}, {} of them untagged. Choose what to keep.",
        proposal.model,
        counted(proposal.analyzed_count, "item"),
        proposal.untagged_count,
    );
    let mut parts = vec![review_heading(l, Some("Suggestions"), summary)];
    if let Some(problem) = &review.problem {
        parts.push(banner(l, t.danger, problem));
    }
    if proposal.is_empty() {
        parts.push(banner(l, t.success, NOTHING_TO_SUGGEST));
        parts.push(
            row()
                .w_full()
                .child(spacer())
                .child(run_button(l, "Run again")),
        );
        return parts;
    }
    parts.push(shelf(entries(proposal).iter().enumerate().map(
        |(index, entry)| {
            let is_chosen = review.selection.contains(entry.suggestion);
            suggestion_row(l, entry, is_chosen, index)
        },
    )));
    let mut actions = row().w_full().gap(8.0).center_y();
    if review.is_applying {
        actions = actions
            .child(spinner(l, 13.0))
            .child(text("Applying…").font(theme::ui(12.5, 450.0)).color(t.soft));
    }
    parts.push(
        actions
            .child(spacer())
            .child(
                button(l, "garden-rerun", "Run again", Emphasis::Ghost)
                    .on_press(|ui: &mut Ui| ui.start_garden_review()),
            )
            .child(
                button(l, "garden-apply", "Apply", Emphasis::Quiet)
                    .on_press(|ui: &mut Ui| ui.apply_garden(false)),
            )
            .child(
                button(
                    l,
                    "garden-apply-all",
                    "Apply and reprocess",
                    Emphasis::Primary,
                )
                .on_press(|ui: &mut Ui| ui.apply_garden(true)),
            ),
    );
    parts
}

fn review(ui: &Ui, l: &Looks, form: &GardenerForm) -> El {
    let t = &l.theme;
    let mut card = col().w_full().gap(16.0);
    match &ui.settings.garden {
        Garden::Idle => {
            let settings = &form.saved.settings;
            let detail = if settings.enabled {
                format!(
                    "{} reads up to {} and suggests tags and collections.",
                    settings.model,
                    counted(
                        usize::try_from(settings.max_items).unwrap_or(usize::MAX),
                        "recent item",
                    ),
                )
            } else {
                "The gardener is off. Running it turns it on with the settings below.".to_string()
            };
            card = card.child(panel(
                l,
                [row()
                    .w_full()
                    .pl(4.0)
                    .gap(20.0)
                    .center_y()
                    .child(review_heading(l, None, detail).shrink())
                    .child(run_button(l, "Run gardener"))],
            ));
        }
        Garden::Analyzing => {
            card = card.child(
                col()
                    .w_full()
                    .child(review_heading(
                        l,
                        Some("Reading your library…"),
                        "This can take a minute with slower models.".to_string(),
                    ))
                    .child(waiting(l, "Working")),
            );
        }
        Garden::Failed(reason) => {
            card = card
                .child(review_heading(
                    l,
                    Some("The review failed"),
                    "Check the model and API key below, then try again.".to_string(),
                ))
                .child(banner(l, t.danger, reason))
                .child(
                    row()
                        .w_full()
                        .child(spacer())
                        .child(run_button(l, "Try again")),
                );
        }
        Garden::Ready(review) => card = card.children(ready(l, review)),
    }
    card
}

fn provider_picker(l: &Looks, form: &GardenerForm) -> El {
    let provider = form.provider();
    let presets = GARDENER_PRESETS
        .into_iter()
        .map(Some)
        .chain([None])
        .map(|preset| {
            let name = preset.map_or("Custom", |preset| preset.name);
            segment(
                l,
                &format!("gardener-provider-{name}"),
                name,
                preset == provider,
            )
            .on_press(move |ui: &mut Ui| {
                if let Some(form) = form_of(ui) {
                    form.choose_provider(preset);
                }
            })
        })
        .collect::<Vec<_>>();
    labeled(l, "Provider", None, segments(l, presets))
}

fn enabled_switch(l: &Looks, form: &GardenerForm) -> El {
    toggle_row(
        l,
        Switch::new(form.enabled)
            .key("gardener-enabled")
            .label("Enable the gardener")
            .hide_label()
            .on_toggle(|ui: &mut Ui| {
                if let Some(form) = form_of(ui) {
                    form.enabled = !form.enabled;
                    form.problem = None;
                }
            })
            .build(&l.kit),
        "Enable the gardener",
        "It only suggests. Nothing changes until you apply it.",
    )
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks) -> El {
    let mut page = col()
        .w_full()
        .gap(24.0)
        .child(page_heading(l, SettingsSection::Gardener));
    let Some(form) = &ui.settings.gardener else {
        return page.child(plugins_gate(ui, l, GARDENER_PLUGIN));
    };
    page = page.child(part(
        l,
        "Review",
        Some("Nothing changes until you apply it."),
        [review(ui, l, form)],
    ));
    let mut model = Vec::new();
    if let Some(problem) = &form.problem {
        model.push(banner(l, l.theme.danger, problem));
    }
    let summary = SavedKey::from(&form.saved).summary();
    model.extend([
        enabled_switch(l, form),
        provider_picker(l, form),
        labeled(
            l,
            "Base URL",
            None,
            text_field(
                l,
                "gardener-base-url",
                &form.base_url,
                "https://…/v1",
                |ui| form_of(ui).map(|form| &mut form.base_url),
            ),
        ),
        row()
            .w_full()
            .gap(16.0)
            .child(col().grow(2.0).shrink().min_w(0.0).child(labeled(
                l,
                "Model",
                None,
                text_field(l, "gardener-model", &form.model, "model name", |ui| {
                    form_of(ui).map(|form| &mut form.model)
                }),
            )))
            .child(col().grow(1.0).shrink().min_w(0.0).child(labeled(
                l,
                "Items to read",
                None,
                text_field(l, "gardener-max-items", &form.max_items, "50", |ui| {
                    form_of(ui).map(|form| &mut form.max_items)
                }),
            ))),
        key_fields(
            l,
            "gardener",
            form.key,
            &summary,
            |ui, kind| {
                if let Some(form) = form_of(ui) {
                    form.key = kind;
                    form.problem = None;
                }
            },
            (&form.api_key, &form.api_key_env),
            (
                |ui| form_of(ui).map(|form| &mut form.api_key),
                |ui| form_of(ui).map(|form| &mut form.api_key_env),
            ),
        ),
    ]);
    page.child(part(
        l,
        "Model",
        Some("The model that reads your library."),
        [panel(l, model)],
    ))
    .child(save_bar(
        l,
        form.is_saving,
        [
            button(l, "gardener-save", "Save", Emphasis::Quiet)
                .on_press(|ui: &mut Ui| ui.save_gardener(false)),
            button(l, "gardener-save-run", "Save and run", Emphasis::Primary)
                .on_press(|ui: &mut Ui| ui.save_gardener(true)),
        ],
    ))
}
