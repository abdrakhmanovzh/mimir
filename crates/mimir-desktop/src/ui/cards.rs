use mimir_cli::presentation::{self, single_line};
use mimir_protocol::ItemSummary;
use rune::text::{RichLayoutOptions, measure_lines_with};
use rune::{Color, Cursor, El, Span, SurfaceFit, TextStyle, Tx, col, el, rich, row, text};

use super::actions::card_key;
use super::content::{self, Citation};
use super::highlight;
use super::icons;
use super::state::{Looks, Ui};
use super::theme::{self, CARD_RADIUS, RING_WIDTH, Syntax};
use super::widgets::{glyph, pressable, span};

const PAD: f32 = 16.0;
const CAPITALS: f32 = 0.71;
const WRAP_STEP: f32 = 8.0;
const FALLBACK_RATIO: f32 = 0.625;
const TALLEST: f32 = 1.9;
const SMALL_PAD: f32 = 28.0;
const SOURCE_LINE: f32 = 16.0;
const CODE_LINE: f32 = 17.0;
const CODE_LINES: usize = 14;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Title,
    Body,
    Figures,
    Excerpt,
    Code,
    Source,
}

impl Look {
    const fn style(self) -> TextStyle {
        match self {
            Self::Title => TextStyle::new(15.0, 500.0).lh(21.0).tracking(-0.1),
            Self::Body => TextStyle::new(14.0, 400.0).lh(21.0),
            Self::Figures => theme::mono(12.5).lh(19.0),
            Self::Excerpt => TextStyle::new(13.0, 400.0).lh(19.0),
            Self::Code => theme::mono(12.0).lh(CODE_LINE),
            Self::Source => TextStyle::new(11.0, 450.0).lh(SOURCE_LINE).tracking(0.5),
        }
    }

    const fn padding(self) -> f32 {
        let style = self.style();
        PAD - (style.line_height - CAPITALS * style.size) / 2.0
    }

    const fn gap(self) -> f32 {
        match self {
            Self::Title => 0.0,
            Self::Source => 4.0,
            Self::Body | Self::Excerpt => 8.0,
            Self::Figures | Self::Code => 10.0,
        }
    }

    const fn most_lines(self) -> usize {
        match self {
            Self::Title => 3,
            Self::Excerpt => 4,
            Self::Body | Self::Figures => 12,
            Self::Code => CODE_LINES,
            Self::Source => 1,
        }
    }
}

#[derive(Debug)]
struct Block {
    look: Look,
    words: String,
    height: f32,
}

impl Block {
    fn new(look: Look, words: String, wrap: f32) -> Self {
        let style = look.style();
        let lines = match look {
            Look::Source => 1,
            Look::Code => words.lines().count(),
            _ => {
                let options = RichLayoutOptions::default().wrap_anywhere();
                measure_lines_with(&words, style, Some(wrap), options).len()
            }
        };
        Self {
            look,
            words,
            height: span(lines.clamp(1, look.most_lines())) * style.line_height,
        }
    }
}

#[derive(Debug)]
pub struct Face {
    pixels: Option<(f32, f32)>,
    has_picture: bool,
    blocks: Vec<Block>,
}

fn figures_or_body(words: &str) -> Look {
    let lines = words.lines().filter(|line| !line.trim().is_empty());
    let is_figure = |line: &str| {
        line.chars().count() <= 36
            && line
                .split_once(':')
                .is_some_and(|(_, value)| value.contains(|letter: char| letter.is_ascii_digit()))
    };
    if lines.clone().count() > 1 && lines.clone().all(is_figure) {
        Look::Figures
    } else {
        Look::Body
    }
}

fn words(item: &ItemSummary) -> Vec<(Look, String)> {
    let citation = Citation::new(item);
    let is_file = item.resolved_kind == "file";
    let has_source = presentation::present(item.source_url.as_deref()).is_some();
    let source = if is_file && !has_source {
        content::file_type(citation.title.as_deref().unwrap_or_default())
    } else {
        citation.source
    };
    if content::is_code(item) {
        let code = content::code_excerpt(item.raw_text.as_deref().unwrap_or_default(), CODE_LINES);
        let title = citation
            .title
            .filter(|title| code.lines().next().map(str::trim) != Some(title));
        return title
            .map(|title| (Look::Title, title))
            .into_iter()
            .chain((!code.is_empty()).then_some((Look::Code, code)))
            .collect();
    }
    if !has_source && !is_file {
        let (title, body) = content::note_text(item);
        return title
            .map(|title| (Look::Title, title))
            .into_iter()
            .chain(body.map(|body| (figures_or_body(&body), body)))
            .collect();
    }
    let mut shown = Vec::new();
    if let Some(title) = citation.title {
        shown.push((Look::Title, title));
        shown.push((Look::Source, source.to_uppercase()));
    } else {
        shown.push((Look::Title, source));
    }
    if item.preview_blob_id.is_none() {
        shown.extend(citation.body.map(|body| (Look::Excerpt, body)));
    }
    shown
}

impl Face {
    #[must_use]
    pub fn new(item: &ItemSummary, wrap: f32) -> Self {
        let shown = if content::is_picture(item) {
            Vec::new()
        } else {
            words(item)
        };
        Self {
            pixels: content::preview_size(item),
            has_picture: item.preview_blob_id.is_some(),
            blocks: shown
                .into_iter()
                .map(|(look, words)| Block::new(look, words, wrap))
                .collect(),
        }
    }

    fn natural_height(&self, width: f32) -> f32 {
        let ratio = self
            .pixels
            .map_or(FALLBACK_RATIO, |(wide, tall)| tall / wide);
        (width * ratio).round()
    }

    fn is_small(&self, width: f32) -> bool {
        self.pixels.is_some_and(|(wide, _)| wide < width / 2.0)
    }

    fn picture_height(&self, width: f32) -> f32 {
        match self.pixels {
            _ if !self.has_picture => 0.0,
            Some((_, tall)) if self.is_small(width) => tall.min(width * TALLEST) + 2.0 * SMALL_PAD,
            _ => self.natural_height(width).min((width * TALLEST).round()),
        }
    }

    #[must_use]
    pub fn height(&self, width: f32) -> f32 {
        let gaps: f32 = self
            .blocks
            .iter()
            .skip(1)
            .map(|block| block.look.gap())
            .sum();
        let text: f32 = self.blocks.iter().map(|block| block.height).sum();
        let ends = self.blocks.first().zip(self.blocks.last());
        let padding = ends.map_or(0.0, |(first, last)| {
            first.look.padding() + last.look.padding()
        });
        (self.picture_height(width) + padding + gaps + text).max(48.0)
    }
}

#[must_use]
pub fn wrap_width(width: f32) -> f32 {
    ((width - 2.0 * PAD) / WRAP_STEP).floor() * WRAP_STEP
}

fn code_line(line: &str, ink: Color, syntax: &Syntax) -> El {
    if line.is_empty() {
        return el().h(CODE_LINE);
    }
    let spans = highlight::tokens(line)
        .into_iter()
        .map(|(range, token)| Span::new(range.start, range.end).color(token.color(syntax)))
        .collect();
    rich(line.to_string(), spans)
        .font(Look::Code.style())
        .color(ink)
        .truncate_fade()
}

fn source(l: &Looks, item: &ItemSummary, words: &str) -> El {
    let t = &l.theme;
    let line = |words: String, color: Color| {
        text(words)
            .font(Look::Source.style())
            .color(color)
            .truncate()
    };
    let status = presentation::status_label(item.status).map(|status| {
        let color = if status == "failed" {
            t.danger
        } else {
            t.faint
        };
        line(status.to_uppercase(), color)
    });
    row()
        .w_full()
        .gap(12.0)
        .child(line(words.to_string(), t.faint).shrink().min_w(0.0))
        .children(status)
}

fn block(l: &Looks, item: &ItemSummary, shown: &Block, gap: f32) -> El {
    let t = &l.theme;
    let look = shown.look;
    match look {
        Look::Source => source(l, item, &shown.words),
        Look::Code => col().w_full().children(
            shown
                .words
                .lines()
                .map(|line| code_line(line, t.ink, &t.syntax)),
        ),
        _ => text(shown.words.clone())
            .font(look.style())
            .color(if look == Look::Excerpt { t.soft } else { t.ink })
            .wrap_anywhere()
            .max_lines(look.most_lines()),
    }
    .h(shown.height)
    .mt(gap)
}

fn picture(ui: &Ui, l: &Looks, item: &ItemSummary, face: &Face, width: f32) -> El {
    let t = &l.theme;
    let height = face.picture_height(width);
    let frame = col().size(width, height).fill(t.stage);
    let Some(image) = ui
        .images
        .thumbnail(item)
        .filter(|image| image.error().is_none())
    else {
        return frame
            .center()
            .child(glyph(icons::kind(&item.resolved_kind), 22.0, t.faint));
    };
    if let Some((wide, tall)) = face.pixels.filter(|_| face.is_small(width)) {
        return frame.center().child(
            el().size(wide, tall)
                .pixels_fit(image.pixels(), SurfaceFit::Fit),
        );
    }
    frame.clip_y().child(
        el().size(width, face.natural_height(width))
            .shrink_by(0.0)
            .pixels_fit(image.pixels(), SurfaceFit::Fill),
    )
}

#[must_use]
pub fn card(
    ui: &Ui,
    l: &Looks,
    item: &ItemSummary,
    face: &Face,
    size: (f32, f32),
    is_marked: bool,
) -> El {
    let t = &l.theme;
    let (width, height) = size;
    let item_id = item.id.clone();
    let writing = face.blocks.first().map(|first| {
        let mut writing = col()
            .w(wrap_width(width) + PAD)
            .pl(PAD)
            .pt(first.look.padding());
        for (index, shown) in face.blocks.iter().enumerate() {
            let gap = if index == 0 { 0.0 } else { shown.look.gap() };
            writing = writing.child(block(l, item, shown, gap));
        }
        writing
    });
    let name = single_line(&presentation::title(item));
    let name = presentation::status_label(item.status)
        .map_or_else(|| name.clone(), |status| format!("{name}, {status}"));
    let card = pressable(col(), &name)
        .key(card_key(&item.id))
        .cursor(Cursor::Default)
        .size(width, height)
        .radius(CARD_RADIUS)
        .fill(t.surface)
        .hover_fill(t.hover)
        .focus_ring(RING_WIDTH, 2.0, t.ring())
        .child(
            col()
                .size(width, height)
                .clip_rounded(CARD_RADIUS)
                .children(face.has_picture.then(|| picture(ui, l, item, face, width)))
                .children(writing),
        )
        .on_press(move |ui: &mut Ui, tx: &mut Tx| ui.open_item(&item_id, tx));
    if is_marked {
        card.a11y_selected(true)
            .a11y_focused()
            .outline(RING_WIDTH, 2.0, t.ring())
    } else {
        card
    }
}
