use mimir_cli::ai::SavedKey;
use mimir_cli::ai::draft::KeyKind;
use mimir_cli::error::MimirResult;
use mimir_cli::garden::draft::GardenerDraft;
use mimir_cli::garden::{
    ApplyReport, GARDENER_PRESETS, GardenProposal, GardenSelection, GardenTarget, GardenerPreset,
    Suggestion, apply_proposal, counted, matching_gardener_preset,
};
use mimir_cli::plugin_settings::{
    CLASSIFIER_PLUGIN, GARDENER_PLUGIN, SavedClassifier, SavedGardener, SettingsChange,
    classifier_settings, find_plugin, gardener_request, gardener_settings, missing_plugin,
    validate_gardener,
};
use mimir_platform::GardenerSettings;
use mimir_protocol::{PluginInfo, UpdatePluginRequest};
use rune::{El, TextEdit, col, row, text};
use rune_kit::Switch;

use super::classifier::{AiForm, key_fields};
use super::{blurb, heading, part, plugins_gate};
use crate::recall::{ConnectionStatus, RecallHandle, Tone};
use crate::route::{Route, SettingsSection};
use crate::ui::icons;
use crate::ui::state::{Looks, Ui};
use crate::ui::theme::{self, KEY_RADIUS, RING_WIDTH};
use crate::ui::widgets::{
    Emphasis, Word, actions, banner, button, glyph, group, labeled, listed, pressable, segment,
    segments, settings_word, shelf, text_field, toggle_row,
};

const LLM_PLUGIN_PREFIX: &str = "llm-";
const ACTION_HOOK: &str = "plugin.action";

pub struct GardenerForm {
    saved: SavedGardener,
    pub enabled: bool,
    pub llm_plugin: String,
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
            llm_plugin: draft.llm_plugin,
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
            llm_plugin: self.llm_plugin.clone(),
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

    pub fn choose_llm_plugin(&mut self, llm_plugin: String) {
        self.llm_plugin = llm_plugin;
        self.problem = None;
    }

    pub fn is_changed(&self) -> bool {
        self.draft() != GardenerDraft::from(&self.saved)
    }

    fn is_ready_to_run(&self) -> bool {
        self.saved.settings.enabled && !self.is_changed()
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

struct DeskGarden {
    recall: RecallHandle,
    classifier: Option<PluginInfo>,
}

impl GardenTarget for DeskGarden {
    async fn taxonomy(&mut self) -> MimirResult<SavedClassifier> {
        let plugins = self.recall.fetch_plugins().await?;
        find_plugin(&plugins, CLASSIFIER_PLUGIN)
            .map(classifier_settings)
            .ok_or_else(|| missing_plugin(CLASSIFIER_PLUGIN))
    }

    async fn update_classifier(&mut self, request: UpdatePluginRequest) -> MimirResult<PluginInfo> {
        let updated = self
            .recall
            .update_plugin(CLASSIFIER_PLUGIN.to_string(), request)
            .await?;
        self.classifier = Some(updated.clone());
        Ok(updated)
    }

    async fn create_collections(&mut self, names: Vec<String>) -> MimirResult<usize> {
        self.recall.garden_apply_collections(names).await
    }

    async fn reprocess(&mut self, item_ids: Vec<String>) -> MimirResult<usize> {
        self.recall.reprocess_items(item_ids).await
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

    pub fn confirm_gardener(&mut self) {
        let is_changed = self
            .settings
            .gardener
            .as_ref()
            .is_some_and(GardenerForm::is_changed);
        match &self.settings.garden {
            Garden::Ready(review) if !is_changed && !review.proposal.is_empty() => {
                self.apply_garden(true);
            }
            _ => self.save_gardener(true),
        }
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
        let recall = live.recall.clone();
        let applied = async move {
            let mut target = DeskGarden {
                recall,
                classifier: None,
            };
            let report = apply_proposal(&accepted, reprocesses, &mut target).await?;
            Ok::<_, mimir_cli::error::MimirError>((report, target.classifier))
        };
        live.then(applied, |ui, applied, _| match applied {
            Ok((report, classifier)) => {
                ui.settings.garden = Garden::Idle;
                if let Some(plugin) = classifier {
                    ui.settings.classifier = Some(AiForm::new(classifier_settings(&plugin)));
                }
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
                .wrap_anywhere(),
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
                        .wrap_anywhere()
                        .grow(1.0)
                        .shrink(),
                ),
        );
    }
    listed(l, pressable(row(), entry.name))
        .role("checkbox")
        .checked(is_chosen)
        .key(format!("suggestion-{index}"))
        .py(16.0)
        .gap(14.0)
        .items_start()
        .focus_ring(RING_WIDTH, 4.0, t.ring())
        .child(mark)
        .child(body)
        .on_press(move |ui: &mut Ui| ui.toggle_suggestion(suggestion))
}

fn review_heading(l: &Looks, title: Option<&str>, detail: String) -> El {
    let t = &l.theme;
    col()
        .w_full()
        .gap(4.0)
        .children(title.map(|title| text(title).font(theme::title(15.0)).color(t.ink)))
        .child(
            text(detail)
                .font(theme::ui(14.0, 400.0).lh(21.0))
                .color(t.soft)
                .wrap_anywhere(),
        )
}

fn ready(l: &Looks, review: &Review) -> El {
    let proposal = &review.proposal;
    let read = counted(proposal.analyzed_count, "item");
    if proposal.is_empty() {
        let detail = format!(
            "{} read {read}. Your tags already fit them.",
            proposal.model
        );
        return review_heading(l, Some("Nothing to suggest"), detail);
    }
    let summary = format!(
        "{} read {read}, {} of them untagged. Choose what to keep.",
        proposal.model, proposal.untagged_count,
    );
    let rows = entries(proposal)
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let is_chosen = review.selection.contains(entry.suggestion);
            suggestion_row(l, entry, is_chosen, index)
        })
        .collect::<Vec<_>>();
    col()
        .w_full()
        .gap(20.0)
        .child(review_heading(l, None, summary))
        .child(shelf(rows))
}

fn installed_plugins(ui: &Ui) -> &[PluginInfo] {
    ui.recall
        .plugins
        .ready()
        .map_or(&[], |plugins| plugins.as_slice())
}

fn plugin_name<'a>(ui: &'a Ui, plugin_id: &'a str) -> &'a str {
    find_plugin(installed_plugins(ui), plugin_id).map_or(plugin_id, |plugin| &plugin.name)
}

fn llm_plugin_ids<'a>(ui: &'a Ui, form: &'a GardenerForm) -> Vec<&'a str> {
    let mut ids: Vec<&str> = installed_plugins(ui)
        .iter()
        .filter(|plugin| {
            plugin.id.starts_with(LLM_PLUGIN_PREFIX)
                && plugin.hooks.iter().any(|hook| hook == ACTION_HOOK)
        })
        .map(|plugin| plugin.id.as_str())
        .collect();
    let saved = form.saved.settings.llm_plugin.as_deref();
    for id in [saved.unwrap_or_default(), &form.llm_plugin] {
        if !id.is_empty() && !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

fn review(ui: &Ui, l: &Looks, form: &GardenerForm) -> El {
    let settings = &form.saved.settings;
    let llm_plugin = settings.llm_plugin.as_deref();
    match &ui.settings.garden {
        Garden::Idle => {
            let detail = if settings.enabled {
                format!(
                    "{} reads up to {} and suggests tags and collections.",
                    llm_plugin.map_or(settings.model.as_str(), |id| plugin_name(ui, id)),
                    counted(
                        usize::try_from(settings.max_items).unwrap_or(usize::MAX),
                        "recent item",
                    ),
                )
            } else {
                "The gardener is off. Running it turns it on with the settings below.".to_string()
            };
            review_heading(l, None, detail)
        }
        Garden::Analyzing => review_heading(
            l,
            None,
            "This can take a minute with slower models.".to_string(),
        ),
        Garden::Failed(reason) => col()
            .w_full()
            .gap(16.0)
            .child(review_heading(
                l,
                Some("The review failed"),
                if llm_plugin.is_some() {
                    "Check the LLM plugin in Settings → Plugins, then try again.".to_string()
                } else {
                    "Check the model and API key below, then try again.".to_string()
                },
            ))
            .child(banner(l, l.theme.danger, reason)),
        Garden::Ready(review) => ready(l, review),
    }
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
    labeled(l, "Provider", None, segments(l, "Provider", presets))
}

fn source_picker(ui: &Ui, l: &Looks, form: &GardenerForm) -> El {
    let options = [""]
        .into_iter()
        .chain(llm_plugin_ids(ui, form))
        .map(|id| {
            let (key, name) = if id.is_empty() {
                ("direct", "Direct")
            } else {
                (id, plugin_name(ui, id))
            };
            let llm_plugin = id.to_string();
            segment(
                l,
                &format!("gardener-source-{key}"),
                name,
                id == form.llm_plugin,
            )
            .on_press(move |ui: &mut Ui| {
                if let Some(form) = form_of(ui) {
                    form.choose_llm_plugin(llm_plugin.clone());
                }
            })
        })
        .collect::<Vec<_>>();
    labeled(l, "LLM source", None, segments(l, "LLM source", options))
}

fn llm_plugin_note(ui: &Ui, l: &Looks, plugin_id: &str) -> El {
    let quiet = |note: String| {
        text(note)
            .font(theme::ui(13.0, 400.0).lh(19.5))
            .color(l.theme.soft)
            .wrap_anywhere()
    };
    let warning = |note: String| banner(l, l.theme.warning, &note);
    match find_plugin(installed_plugins(ui), plugin_id) {
        Some(plugin) if plugin.enabled => quiet(format!(
            "{} is on. Configure it in Settings → Plugins.",
            plugin.name
        )),
        Some(plugin) => warning(format!(
            "{} is off. Turn it on in Settings → Plugins before you run a review.",
            plugin.name
        )),
        None if ui.recall.plugins.ready().is_none() => {
            quiet(format!("Configure {plugin_id} in Settings → Plugins."))
        }
        None => warning(format!("This server has no {plugin_id} plugin.")),
    }
    .key("gardener-llm-note")
}

fn items_field(l: &Looks, form: &GardenerForm) -> El {
    labeled(
        l,
        "Items to read",
        None,
        text_field(
            l,
            ("gardener-max-items", "Items to read"),
            &form.max_items,
            "50",
            |ui| form_of(ui).map(|form| &mut form.max_items),
        ),
    )
}

fn direct_fields(l: &Looks, form: &GardenerForm) -> [El; 4] {
    let summary = SavedKey::from(&form.saved).summary();
    [
        provider_picker(l, form),
        labeled(
            l,
            "Base URL",
            None,
            text_field(
                l,
                ("gardener-base-url", "Base URL"),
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
                text_field(
                    l,
                    ("gardener-model", "Model"),
                    &form.model,
                    "model name",
                    |ui| form_of(ui).map(|form| &mut form.model),
                ),
            )))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .child(items_field(l, form)),
            ),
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
    ]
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
        "Running a review also turns this on.",
    )
}

#[must_use]
pub fn view(ui: &Ui, l: &Looks) -> El {
    let mut page = col()
        .w_full()
        .gap(24.0)
        .child(heading([blurb(l, SettingsSection::Gardener)]));
    let Some(form) = &ui.settings.gardener else {
        return page.child(plugins_gate(ui, l, GARDENER_PLUGIN));
    };
    page = page.child(part(
        l,
        "Review",
        Some("Nothing changes on its own."),
        [review(ui, l, form)],
    ));
    let mut model = vec![enabled_switch(l, form), source_picker(ui, l, form)];
    if form.llm_plugin.is_empty() {
        model.extend(direct_fields(l, form));
    } else {
        model.push(llm_plugin_note(ui, l, &form.llm_plugin));
        model.push(items_field(l, form));
    }
    page.child(part(
        l,
        "Model",
        Some("The model that reads your library."),
        [group(model)],
    ))
}

fn review_actions(l: &Looks, review: &Review) -> El {
    let suggestions = review.proposal.suggestions();
    let chosen = suggestions
        .iter()
        .filter(|suggestion| review.selection.contains(**suggestion))
        .count();
    let count = format!("{chosen} of {} chosen", suggestions.len());
    let word = match &review.problem {
        _ if review.is_applying => Word::Busy("Applying…"),
        Some(problem) => Word::Said(l.theme.danger, problem),
        None => Word::Noted(&count),
    };
    actions(
        l,
        word,
        [
            button(l, "garden-rerun", "Run again", Emphasis::Ghost)
                .on_press(|ui: &mut Ui| ui.start_garden_review()),
            button(l, "garden-apply", "Apply", Emphasis::Quiet)
                .on_press(|ui: &mut Ui| ui.apply_garden(false)),
            button(
                l,
                "garden-apply-all",
                "Apply and reprocess",
                Emphasis::Primary,
            )
            .on_press(|ui: &mut Ui| ui.apply_garden(true)),
        ],
    )
}

pub fn footer(ui: &Ui, l: &Looks) -> Option<El> {
    let form = ui.settings.gardener.as_ref()?;
    let word = settings_word(l, form.is_saving, form.problem.as_ref(), form.is_changed());
    if form.is_changed() {
        return Some(actions(
            l,
            word,
            [
                button(l, "gardener-save", "Save", Emphasis::Quiet)
                    .on_press(|ui: &mut Ui| ui.save_gardener(false)),
                button(l, "gardener-save-run", "Save and run", Emphasis::Primary)
                    .on_press(|ui: &mut Ui| ui.save_gardener(true)),
            ],
        ));
    }
    let name = match &ui.settings.garden {
        Garden::Analyzing => return Some(actions(l, Word::Busy("Reading your library…"), [])),
        Garden::Ready(review) if !review.proposal.is_empty() => {
            return Some(review_actions(l, review));
        }
        Garden::Ready(_) => "Run again",
        Garden::Failed(_) => "Try again",
        Garden::Idle => "Run gardener",
    };
    Some(actions(
        l,
        word,
        [button(l, "garden-run", name, Emphasis::Primary)
            .on_press(|ui: &mut Ui| ui.save_gardener(true))],
    ))
}
