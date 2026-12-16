use gpui::{
    App, Context, Div, FocusHandle, FontWeight, ScrollHandle, SharedString, Stateful, Task, Window,
    div, prelude::*, px, rgb,
};

use super::ai_form::REMOTE_NOTICE;
use super::form::{button, heading, wide_overlay};
use super::launcher::Launcher;
use super::results::{banner, pill};
use super::theme;
use crate::garden::{
    GardenProposal, GardenSelection, NOTHING_TO_SUGGEST, ProposedTag, Suggestion, counted,
};
use crate::presentation::single_line;

mod settings;

pub use settings::{GardenerChoice, GardenerForm};

pub const REVIEW_KEY_CONTEXT: &str = "GardenReview";
const LIST_HEIGHT: f32 = 340.;

pub enum GardenerModal {
    Settings(GardenerForm),
    Review(GardenReview),
}

pub enum ReviewPhase {
    Analyzing { _task: Task<()> },
    Failed(String),
    Ready(Review),
}

pub struct Review {
    proposal: GardenProposal,
    suggestions: Vec<Suggestion>,
    selection: GardenSelection,
    cursor: usize,
    pub problem: Option<String>,
    pub is_applying: bool,
}

impl Review {
    pub fn new(proposal: GardenProposal) -> Self {
        Self {
            suggestions: proposal.suggestions(),
            selection: GardenSelection::all(&proposal),
            proposal,
            cursor: 0,
            problem: None,
            is_applying: false,
        }
    }

    pub fn accepted(&self) -> GardenProposal {
        self.selection.accepted(&self.proposal)
    }
}

pub struct GardenReview {
    focus: FocusHandle,
    scroll: ScrollHandle,
    is_remote: bool,
    pub phase: ReviewPhase,
}

impl GardenReview {
    pub fn new(phase: ReviewPhase, is_remote: bool, cx: &App) -> Self {
        Self {
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            is_remote,
            phase,
        }
    }

    pub const fn is_applying(&self) -> bool {
        matches!(&self.phase, ReviewPhase::Ready(review) if review.is_applying)
    }

    pub fn move_cursor(&mut self, step: isize) {
        if let ReviewPhase::Ready(review) = &mut self.phase {
            let last = review.suggestions.len().saturating_sub(1);
            review.cursor = review.cursor.saturating_add_signed(step).min(last);
            self.scroll.scroll_to_item(review.cursor);
        }
    }

    pub fn toggle_current(&mut self) {
        if let ReviewPhase::Ready(review) = &mut self.phase
            && !review.is_applying
            && let Some(suggestion) = review.suggestions.get(review.cursor)
        {
            review.selection.toggle(*suggestion);
            review.problem = None;
        }
    }

    pub fn toggle_at(&mut self, index: usize) {
        if let ReviewPhase::Ready(review) = &mut self.phase {
            review.cursor = index;
        }
        self.toggle_current();
    }

    fn render(&self, cx: &Context<Launcher>) -> Div {
        wide_overlay(
            div()
                .key_context(REVIEW_KEY_CONTEXT)
                .track_focus(&self.focus)
                .child(self.render_header())
                .children(self.is_remote.then(|| {
                    banner(
                        theme::WARNING,
                        "The active profile is remote. Tag changes apply to the server on this computer.".into(),
                    )
                }))
                .child(self.render_body(cx))
                .child(self.render_buttons(cx)),
        )
    }

    fn render_header(&self) -> Div {
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(heading("Taxonomy Gardener"));
        let ReviewPhase::Ready(review) = &self.phase else {
            return header;
        };
        let GardenProposal {
            analyzed_count,
            untagged_count,
            model,
            ..
        } = &review.proposal;
        header
            .children(review.is_applying.then(|| pill(theme::WARNING, "applying")))
            .child(div().flex_1())
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(rgb(theme::TEXT_MUTED))
                    .child(format!(
                        "{} analyzed · {untagged_count} untagged · {model}",
                        counted(*analyzed_count, "item")
                    )),
            )
    }

    fn render_body(&self, cx: &Context<Launcher>) -> Div {
        let review = match &self.phase {
            ReviewPhase::Analyzing { .. } => return notice("Analyzing vault with System 2..."),
            ReviewPhase::Failed(problem) => {
                return banner(theme::DANGER, single_line(problem).into());
            }
            ReviewPhase::Ready(review) if review.suggestions.is_empty() => {
                return notice(NOTHING_TO_SUGGEST);
            }
            ReviewPhase::Ready(review) => review,
        };
        let rows = review
            .suggestions
            .iter()
            .enumerate()
            .filter_map(|(index, suggestion)| {
                let card = Card::new(&review.proposal, *suggestion)?;
                let is_selected = review.selection.contains(*suggestion);
                Some(
                    card.render(index, is_selected, cx)
                        .when(index == review.cursor, |row| row.bg(rgb(theme::SELECTED))),
                )
            });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_3()
            .children(
                review
                    .problem
                    .as_ref()
                    .map(|problem| banner(theme::DANGER, single_line(problem).into())),
            )
            .child(
                div()
                    .id("suggestions")
                    .flex()
                    .flex_col()
                    .gap_1()
                    .max_h(px(LIST_HEIGHT))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .children(rows),
            )
    }

    fn render_buttons(&self, cx: &Context<Launcher>) -> Div {
        let can_apply = matches!(
            &self.phase,
            ReviewPhase::Ready(review) if !review.suggestions.is_empty() && !review.is_applying
        );
        let can_rerun = !self.is_applying() && !matches!(self.phase, ReviewPhase::Analyzing { .. });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                button("gardener-settings", "Settings", theme::TEXT_MUTED).on_click(
                    cx.listener(|launcher, _, _, cx| launcher.open_gardener_settings(cx)),
                ),
            )
            .children(can_rerun.then(|| {
                button("rerun-gardener", "Re-run", theme::TEXT_MUTED)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.rerun_gardener(cx)))
            }))
            .child(div().flex_1())
            .child(
                button("close-gardener", "Close", theme::TEXT_MUTED)
                    .on_click(cx.listener(|launcher, _, _, cx| launcher.leave_gardener(cx))),
            )
            .when(can_apply, |buttons| {
                buttons
                    .child(button("apply-garden", "Apply", theme::ACCENT).on_click(
                        cx.listener(|launcher, _, _, cx| launcher.apply_garden(false, cx)),
                    ))
                    .child(
                        button("apply-and-reprocess", "Apply & Reprocess", theme::ACCENT).on_click(
                            cx.listener(|launcher, _, _, cx| launcher.apply_garden(true, cx)),
                        ),
                    )
            })
    }
}

impl GardenerModal {
    pub fn initial_focus(&self) -> FocusHandle {
        match self {
            Self::Settings(form) => form.initial_focus().clone(),
            Self::Review(review) => review.focus.clone(),
        }
    }

    pub fn focus_targets(&self, cx: &App) -> Vec<FocusHandle> {
        match self {
            Self::Settings(form) => form.focus_targets(cx),
            Self::Review(review) => vec![review.focus.clone()],
        }
    }

    pub const fn hints(&self) -> &'static str {
        match self {
            Self::Settings(_) => {
                "Enter Save · Ctrl+Enter Save & Run · Tab Next field · ←→ Choose · Esc Cancel"
            }
            Self::Review(GardenReview {
                phase: ReviewPhase::Ready(review),
                ..
            }) if !review.suggestions.is_empty() => {
                "Space Toggle · Enter Apply · Ctrl+Enter Apply & Reprocess · Esc Close"
            }
            Self::Review(_) => "Ctrl+R Re-run · Esc Close",
        }
    }

    pub fn render(&self, window: &Window, cx: &Context<Launcher>) -> Div {
        match self {
            Self::Settings(form) => form.render(window, cx),
            Self::Review(review) => review.render(cx),
        }
    }
}

struct Card {
    kind: (u32, &'static str),
    title: String,
    description: Option<String>,
    reason: String,
    matches: usize,
}

impl Card {
    fn new(proposal: &GardenProposal, suggestion: Suggestion) -> Option<Self> {
        Some(match suggestion {
            Suggestion::NewTag(index) => {
                let ProposedTag {
                    name,
                    true_description,
                    reason,
                    matching_item_ids,
                    ..
                } = proposal.new_tags.get(index)?;
                Self {
                    kind: (theme::SUCCESS, "new tag"),
                    title: format!("#{name}"),
                    description: Some(true_description.clone()),
                    reason: reason.clone(),
                    matches: matching_item_ids.len(),
                }
            }
            Suggestion::ImprovedTag(index) => {
                let tag = proposal.improved_tags.get(index)?;
                Self {
                    kind: (theme::WARNING, "improved tag"),
                    title: format!("#{}", tag.name),
                    description: Some(tag.true_description.clone()),
                    reason: tag.reason.clone(),
                    matches: 0,
                }
            }
            Suggestion::NewCollection(index) => {
                let collection = proposal.new_collections.get(index)?;
                Self {
                    kind: (theme::ACCENT, "new collection"),
                    title: collection.name.clone(),
                    description: None,
                    reason: collection.reason.clone(),
                    matches: collection.matching_item_ids.len(),
                }
            }
        })
    }

    fn render(self, index: usize, is_selected: bool, cx: &Context<Launcher>) -> Stateful<Div> {
        let (color, kind) = self.kind;
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .child(self.title),
            )
            .child(pill(color, kind))
            .children((self.matches > 0).then(|| {
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .text_color(rgb(theme::TEXT_FAINT))
                    .child(counted(self.matches, "matching item"))
            }));
        let details = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(heading)
            .children(self.description.map(|text| detail(text, theme::TEXT_MUTED)))
            .children((!self.reason.is_empty()).then(|| detail(self.reason, theme::TEXT_FAINT)));
        div()
            .id(index)
            .flex()
            .flex_none()
            .items_start()
            .gap_3()
            .px_3()
            .py_2()
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|row| row.bg(rgb(theme::HOVERED)))
            .on_click(cx.listener(move |launcher, _, _, cx| {
                launcher.toggle_suggestion(Some(index), cx);
            }))
            .child(checkbox(is_selected))
            .child(details)
    }
}

fn detail(text: String, color: u32) -> Div {
    div().text_size(px(12.)).text_color(rgb(color)).child(text)
}

fn checkbox(is_checked: bool) -> Div {
    let border = if is_checked {
        theme::ACCENT
    } else {
        theme::TEXT_FAINT
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .mt(px(1.))
        .rounded(px(4.))
        .border_1()
        .border_color(rgb(border))
        .text_size(px(11.))
        .line_height(px(14.))
        .text_color(rgb(theme::BACKGROUND))
        .when(is_checked, |mark| mark.bg(rgb(theme::ACCENT)).child("✓"))
}

fn notice(message: impl Into<SharedString>) -> Div {
    div()
        .flex()
        .flex_none()
        .justify_center()
        .py_8()
        .text_color(rgb(theme::TEXT_MUTED))
        .child(message.into())
}
