use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextBuffer {
    text: String,
    is_multiline: bool,
    selection: Range<usize>,
    marked: Option<Range<usize>>,
}

impl TextBuffer {
    pub fn new(text: &str, is_multiline: bool) -> Self {
        let mut buffer = Self {
            is_multiline,
            ..Self::default()
        };
        buffer.insert(None, text);
        buffer
    }

    pub const fn is_multiline(&self) -> bool {
        self.is_multiline
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub const fn selection(&self) -> &Range<usize> {
        &self.selection
    }

    pub const fn marked(&self) -> Option<&Range<usize>> {
        self.marked.as_ref()
    }

    pub const fn cursor(&self) -> usize {
        self.selection.end
    }

    pub const fn move_to(&mut self, offset: usize) {
        self.selection = offset..offset;
    }

    pub const fn select_all(&mut self) {
        self.selection = 0..self.text.len();
    }

    pub const fn select(&mut self, range: Range<usize>) {
        self.selection = range;
    }

    pub fn left(&mut self) {
        self.move_to(if self.selection.is_empty() {
            self.previous_boundary()
        } else {
            self.selection.start
        });
    }

    pub fn right(&mut self) {
        self.move_to(if self.selection.is_empty() {
            self.next_boundary()
        } else {
            self.selection.end
        });
    }

    pub fn home(&mut self) {
        self.move_to(self.line_start());
    }

    pub fn end(&mut self) {
        let cursor = self.cursor();
        let line_end = self.text[cursor..].find('\n');
        self.move_to(line_end.map_or(self.text.len(), |length| cursor + length));
    }

    pub fn backspace(&mut self) {
        if self.selection.is_empty() {
            self.selection.start = self.previous_boundary();
        }
        self.insert(None, "");
    }

    pub fn delete(&mut self) {
        if self.selection.is_empty() {
            self.selection.end = self.next_boundary();
        }
        self.insert(None, "");
    }

    pub fn delete_word(&mut self) {
        if self.selection.is_empty() {
            let before = self.text[..self.cursor()].trim_end();
            self.selection.start = before
                .char_indices()
                .rfind(|(_, c)| c.is_whitespace())
                .map_or(0, |(index, c)| index + c.len_utf8());
        }
        self.insert(None, "");
    }

    pub fn delete_to_start(&mut self) {
        self.selection.start = self.line_start();
        self.insert(None, "");
    }

    pub fn insert(&mut self, range: Option<Range<usize>>, text: &str) {
        let range = self.replacement_range(range);
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let text = if self.is_multiline {
            text
        } else {
            text.replace('\n', " ")
        };
        self.text.replace_range(range.clone(), &text);
        self.move_to(range.start + text.len());
        self.marked = None;
    }

    pub fn compose(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selection_utf16: Option<Range<usize>>,
    ) {
        let start = self.replacement_range(range.clone()).start;
        self.insert(range, text);
        let end = self.cursor();
        self.marked = (end > start).then_some(start..end);
        if let Some(selection) = selection_utf16 {
            let base = self.to_utf16(start);
            let limit = self.to_utf16(end);
            self.selection = self.utf8_range(
                &((base + selection.start).min(limit)..(base + selection.end).min(limit)),
            );
        }
    }

    pub const fn finish_composition(&mut self) {
        self.marked = None;
    }

    pub fn utf16_range(&self, range: &Range<usize>) -> Range<usize> {
        self.to_utf16(range.start)..self.to_utf16(range.end)
    }

    pub fn utf8_range(&self, range: &Range<usize>) -> Range<usize> {
        self.to_utf8(range.start)..self.to_utf8(range.end)
    }

    pub fn to_utf16(&self, offset: usize) -> usize {
        self.text
            .char_indices()
            .take_while(|(index, _)| *index < offset)
            .map(|(_, c)| c.len_utf16())
            .sum()
    }

    pub fn graphemes_before(&self, offset: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .take_while(|(index, _)| *index < offset)
            .count()
    }

    pub fn grapheme_offset(&self, count: usize) -> usize {
        self.text
            .grapheme_indices(true)
            .nth(count)
            .map_or(self.text.len(), |(index, _)| index)
    }

    fn to_utf8(&self, offset: usize) -> usize {
        let mut utf16 = 0;
        self.text
            .char_indices()
            .find(|(_, c)| {
                let reached = utf16 >= offset;
                utf16 += c.len_utf16();
                reached
            })
            .map_or(self.text.len(), |(index, _)| index)
    }

    fn replacement_range(&self, range: Option<Range<usize>>) -> Range<usize> {
        range
            .or_else(|| self.marked.clone())
            .unwrap_or_else(|| self.selection.clone())
    }

    fn line_start(&self) -> usize {
        self.text[..self.cursor()]
            .rfind('\n')
            .map_or(0, |index| index + 1)
    }

    fn previous_boundary(&self) -> usize {
        self.text[..self.cursor()]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(index, _)| index)
    }

    fn next_boundary(&self) -> usize {
        let cursor = self.cursor();
        self.text[cursor..]
            .graphemes(true)
            .next()
            .map_or(cursor, |grapheme| cursor + grapheme.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Edit = fn(&mut TextBuffer);

    fn buffer(marked_up: &str) -> TextBuffer {
        let cursor = marked_up.find('|').unwrap();
        let mut buffer = TextBuffer::new(&marked_up.replace('|', ""), false);
        buffer.move_to(cursor);
        buffer
    }

    #[test]
    fn edits_respect_graphemes_words_and_the_cursor() {
        let cases: [(&str, &str, Edit, &str); 13] = [
            ("backspace", "ab👩‍👩‍👧|c", TextBuffer::backspace, "ab|c"),
            ("backspace at start", "|ab", TextBuffer::backspace, "|ab"),
            ("delete", "a|e\u{301}b", TextBuffer::delete, "a|b"),
            ("delete at end", "ab|", TextBuffer::delete, "ab|"),
            ("left", "aé|b", TextBuffer::left, "a|éb"),
            ("right", "a|éb", TextBuffer::right, "aé|b"),
            ("home", "ab|c", TextBuffer::home, "|abc"),
            ("end", "a|bc", TextBuffer::end, "abc|"),
            (
                "word",
                "tag:rust über  |x",
                TextBuffer::delete_word,
                "tag:rust |x",
            ),
            ("first word", "rust|", TextBuffer::delete_word, "|"),
            ("to start", "abc |def", TextBuffer::delete_to_start, "|def"),
            (
                "replace all",
                "a|bc",
                |b| {
                    b.select_all();
                    b.insert(None, "z");
                },
                "z|",
            ),
            ("paste lines", "a|d", |b| b.insert(None, "b\r\nc"), "ab c|d"),
        ];

        for (name, before, edit, after) in cases {
            let mut actual = buffer(before);
            edit(&mut actual);
            assert_eq!(actual, buffer(after), "{name}");
        }
    }

    #[test]
    fn multiline_text_keeps_line_breaks_and_edits_within_a_line() {
        let cases: [(&str, usize, Edit, &str, usize); 5] = [
            ("ab\ncd\nef", 4, TextBuffer::home, "ab\ncd\nef", 3),
            ("ab\ncd\nef", 4, TextBuffer::end, "ab\ncd\nef", 5),
            ("ab\ncd", 5, TextBuffer::delete_to_start, "ab\n", 3),
            ("ab\ncd", 3, TextBuffer::backspace, "abcd", 2),
            ("ad", 1, |b| b.insert(None, "b\r\nc\r"), "ab\nc\nd", 5),
        ];
        for (before, cursor, edit, after, expected_cursor) in cases {
            let mut buffer = TextBuffer::new(before, true);
            buffer.move_to(cursor);
            edit(&mut buffer);
            assert_eq!(
                (buffer.text(), buffer.cursor()),
                (after, expected_cursor),
                "{before:?} at {cursor}"
            );
        }
    }

    #[test]
    fn masked_positions_round_trip_through_grapheme_counts() {
        let buffer = TextBuffer::new("aé👩\u{200d}👧e\u{301}z", false);
        let boundaries = [0, 1, 3, 14, 17, 18];
        for (count, offset) in boundaries.into_iter().enumerate() {
            assert_eq!(buffer.graphemes_before(offset), count, "{offset}");
            assert_eq!(buffer.grapheme_offset(count), offset, "{count}");
        }
        assert_eq!(buffer.grapheme_offset(99), 18);
    }

    #[test]
    fn composition_is_replaced_by_the_committed_text() {
        let mut actual = buffer("😀|!");
        actual.compose(None, "に", Some(1..1));
        actual.compose(None, "にほ", Some(0..1));
        assert_eq!(actual.text(), "😀にほ!");
        assert_eq!(actual.marked(), Some(&(4..10)));
        assert_eq!(actual.utf16_range(actual.selection()), 2..3);

        actual.insert(None, "日本");
        assert_eq!(actual, buffer("😀日本|!"));
    }
}
