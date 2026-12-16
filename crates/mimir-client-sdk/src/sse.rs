use std::collections::VecDeque;
use std::fmt;
use std::future::poll_fn;
use std::pin::Pin;
use std::task::{Context, Poll};

use bytes::Bytes;
use futures_core::Stream;
use mimir_protocol::ServerEvent;

use crate::error::{ClientError, ClientResult};

const BOM: char = '\u{feff}';

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct SseFrame {
    pub(crate) event: Option<String>,
    pub(crate) data: String,
    pub(crate) id: Option<String>,
}

#[derive(Debug, Default)]
pub(crate) struct SseDecoder {
    buffer: Vec<u8>,
    after_cr: bool,
    started: bool,
    event: Option<String>,
    data: String,
    has_data: bool,
    last_event_id: Option<String>,
    retry_ms: Option<u64>,
}

impl SseDecoder {
    pub(crate) fn feed(&mut self, chunk: &[u8], frames: &mut VecDeque<SseFrame>) {
        let mut input = chunk;
        if self.after_cr && !input.is_empty() {
            self.after_cr = false;
            input = input.strip_prefix(b"\n").unwrap_or(input);
        }

        let mut buffer = std::mem::take(&mut self.buffer);
        buffer.extend_from_slice(input);

        let mut start = 0;
        while let Some(offset) = buffer[start..]
            .iter()
            .position(|byte| matches!(byte, b'\n' | b'\r'))
        {
            let end = start + offset;
            let mut next = end + 1;
            if buffer[end] == b'\r' {
                match buffer.get(next) {
                    Some(b'\n') => next += 1,
                    Some(_) => {}
                    None => self.after_cr = true,
                }
            }
            if let Some(frame) = self.process_line(&String::from_utf8_lossy(&buffer[start..end])) {
                frames.push_back(frame);
            }
            start = next;
        }

        buffer.drain(..start);
        self.buffer = buffer;
    }

    pub(crate) const fn last_event_id(&self) -> Option<&String> {
        self.last_event_id.as_ref()
    }

    pub(crate) const fn retry_ms(&self) -> Option<u64> {
        self.retry_ms
    }

    fn process_line(&mut self, line: &str) -> Option<SseFrame> {
        let line = if self.started {
            line
        } else {
            self.started = true;
            line.strip_prefix(BOM).unwrap_or(line)
        };

        if line.is_empty() {
            return self.dispatch();
        }
        if line.starts_with(':') {
            return None;
        }

        let (field, value) = line.split_once(':').map_or((line, ""), |(field, value)| {
            (field, value.strip_prefix(' ').unwrap_or(value))
        });

        match field {
            "event" => self.event = Some(value.to_string()),
            "data" => {
                if self.has_data {
                    self.data.push('\n');
                }
                self.data.push_str(value);
                self.has_data = true;
            }
            "id" if !value.contains('\0') => self.last_event_id = Some(value.to_string()),
            "retry" => {
                if let Ok(retry) = value.parse::<u64>() {
                    self.retry_ms = Some(retry);
                }
            }
            _ => {}
        }
        None
    }

    fn dispatch(&mut self) -> Option<SseFrame> {
        let event = self.event.take();
        if !self.has_data {
            return None;
        }
        self.has_data = false;
        Some(SseFrame {
            event,
            data: std::mem::take(&mut self.data),
            id: self.last_event_id.clone(),
        })
    }
}

type ByteStream = Pin<Box<dyn Stream<Item = reqwest::Result<Bytes>> + Send>>;

pub struct EventStream {
    inner: ByteStream,
    decoder: SseDecoder,
    pending: VecDeque<SseFrame>,
    finished: bool,
}

impl EventStream {
    pub(crate) fn new<S>(inner: S) -> Self
    where
        S: Stream<Item = reqwest::Result<Bytes>> + Send + 'static,
    {
        Self {
            inner: Box::pin(inner),
            decoder: SseDecoder::default(),
            pending: VecDeque::new(),
            finished: false,
        }
    }

    pub async fn next_event(&mut self) -> Option<ClientResult<ServerEvent>> {
        poll_fn(|cx| Pin::new(&mut *self).poll_next(cx)).await
    }

    #[must_use]
    pub fn last_event_id(&self) -> Option<&str> {
        self.decoder.last_event_id().map(String::as_str)
    }

    #[must_use]
    pub const fn retry_ms(&self) -> Option<u64> {
        self.decoder.retry_ms()
    }
}

impl fmt::Debug for EventStream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("EventStream")
            .field("pending", &self.pending.len())
            .field("finished", &self.finished)
            .finish_non_exhaustive()
    }
}

fn decode_frame(frame: &SseFrame) -> ClientResult<ServerEvent> {
    serde_json::from_str(&frame.data).map_err(|err| {
        ClientError::Decode(format!(
            "invalid `{}` event payload: {err}",
            frame.event.as_deref().unwrap_or("message")
        ))
    })
}

impl Stream for EventStream {
    type Item = ClientResult<ServerEvent>;

    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        let this = self.get_mut();
        loop {
            if let Some(frame) = this.pending.pop_front() {
                return Poll::Ready(Some(decode_frame(&frame)));
            }
            if this.finished {
                return Poll::Ready(None);
            }
            match this.inner.as_mut().poll_next(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Ok(chunk))) => this.decoder.feed(&chunk, &mut this.pending),
                Poll::Ready(Some(Err(err))) => {
                    this.finished = true;
                    return Poll::Ready(Some(Err(ClientError::Http(err))));
                }
                Poll::Ready(None) => this.finished = true,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::future::Future;
    use std::task::Waker;

    use mimir_protocol::ItemStatus;

    use super::*;

    fn decode_chunks(chunks: &[&[u8]]) -> Vec<SseFrame> {
        let mut decoder = SseDecoder::default();
        let mut frames = VecDeque::new();
        for chunk in chunks {
            decoder.feed(chunk, &mut frames);
        }
        frames.into_iter().collect()
    }

    fn frame(event: Option<&str>, data: &str) -> SseFrame {
        SseFrame {
            event: event.map(str::to_string),
            data: data.to_string(),
            id: None,
        }
    }

    mod sse_decoder {
        use super::*;

        #[test]
        fn decodes_single_lf_terminated_event() {
            let frames = decode_chunks(&[b"event: item.created\ndata: {\"a\":1}\n\n"]);

            assert_eq!(frames, vec![frame(Some("item.created"), "{\"a\":1}")]);
        }

        #[test]
        fn decodes_crlf_terminated_event() {
            let frames = decode_chunks(&[b"event: ping\r\ndata: hello\r\n\r\n"]);

            assert_eq!(frames, vec![frame(Some("ping"), "hello")]);
        }

        #[test]
        fn decodes_bare_cr_terminated_event() {
            let frames = decode_chunks(&[b"data: hello\r\r"]);

            assert_eq!(frames, vec![frame(None, "hello")]);
        }

        #[test]
        fn waits_for_lf_after_trailing_cr_across_chunks() {
            let frames = decode_chunks(&[b"data: a\r", b"\ndata: b\r", b"\n\r", b"\n"]);

            assert_eq!(frames, vec![frame(None, "a\nb")]);
        }

        #[test]
        fn reassembles_lines_split_across_chunks() {
            let frames = decode_chunks(&[b"eve", b"nt: item.up", b"dated\nda", b"ta: x\n", b"\n"]);

            assert_eq!(frames, vec![frame(Some("item.updated"), "x")]);
        }

        #[test]
        fn reassembles_utf8_sequences_split_across_chunks() {
            let payload = "data: caf\u{e9} \u{1f600}\n\n".as_bytes();
            let (head, tail) = payload.split_at(10);

            let frames = decode_chunks(&[head, tail]);

            assert_eq!(frames, vec![frame(None, "caf\u{e9} \u{1f600}")]);
        }

        #[test]
        fn ignores_comment_keep_alive_lines() {
            let frames = decode_chunks(&[b":keep-alive\n\n:another\ndata: real\n\n"]);

            assert_eq!(frames, vec![frame(None, "real")]);
        }

        #[test]
        fn joins_multi_line_data_with_newlines() {
            let frames = decode_chunks(&[b"data: first\ndata:second\ndata\n\n"]);

            assert_eq!(frames, vec![frame(None, "first\nsecond\n")]);
        }

        #[test]
        fn strips_only_one_leading_space_from_values() {
            let frames = decode_chunks(&[b"data:  padded\n\n"]);

            assert_eq!(frames, vec![frame(None, " padded")]);
        }

        #[test]
        fn skips_blocks_without_data() {
            let frames = decode_chunks(&[b"event: lonely\n\ndata: next\n\n"]);

            assert_eq!(frames, vec![frame(None, "next")]);
        }

        #[test]
        fn discards_incomplete_trailing_event() {
            let frames = decode_chunks(&[b"data: complete\n\ndata: partial"]);

            assert_eq!(frames, vec![frame(None, "complete")]);
        }

        #[test]
        fn strips_leading_byte_order_mark() {
            let frames = decode_chunks(&["\u{feff}data: x\n\n".as_bytes()]);

            assert_eq!(frames, vec![frame(None, "x")]);
        }

        #[test]
        fn carries_last_event_id_onto_frames() {
            let frames = decode_chunks(&[b"id: 7\ndata: a\n\ndata: b\n\n"]);

            assert_eq!(
                frames.iter().map(|f| f.id.as_deref()).collect::<Vec<_>>(),
                vec![Some("7"), Some("7")]
            );
        }

        #[test]
        fn ignores_ids_containing_nul() {
            let frames = decode_chunks(&[b"id: a\0b\ndata: x\n\n"]);

            assert_eq!(frames, vec![frame(None, "x")]);
        }

        #[test]
        fn records_numeric_retry() {
            let mut decoder = SseDecoder::default();
            let mut frames = VecDeque::new();

            decoder.feed(b"retry: 2500\n", &mut frames);

            assert_eq!(decoder.retry_ms(), Some(2500));
        }

        #[test]
        fn ignores_non_numeric_retry() {
            let mut decoder = SseDecoder::default();
            let mut frames = VecDeque::new();

            decoder.feed(b"retry: soon\n", &mut frames);

            assert_eq!(decoder.retry_ms(), None);
        }

        #[test]
        fn resets_event_name_between_events() {
            let frames = decode_chunks(&[b"event: one\ndata: a\n\ndata: b\n\n"]);

            assert_eq!(frames, vec![frame(Some("one"), "a"), frame(None, "b")]);
        }
    }

    struct ChunkStream(VecDeque<Bytes>);

    impl Stream for ChunkStream {
        type Item = reqwest::Result<Bytes>;

        fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.get_mut().0.pop_front().map(Ok))
        }
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let mut cx = Context::from_waker(Waker::noop());
        let mut future = std::pin::pin!(future);
        loop {
            if let Poll::Ready(output) = future.as_mut().poll(&mut cx) {
                return output;
            }
        }
    }

    fn event_stream(chunks: &[&'static [u8]]) -> EventStream {
        EventStream::new(ChunkStream(
            chunks.iter().copied().map(Bytes::from_static).collect(),
        ))
    }

    mod event_stream {
        use super::*;

        #[test]
        fn decodes_server_events_from_chunks() {
            let mut stream = event_stream(&[
                b"event: item.created\ndata: {\"type\":\"item_created\",",
                b"\"item_id\":\"01\",\"status\":\"pending\"}\n\n",
            ]);

            let event = block_on(stream.next_event()).unwrap().unwrap();

            assert_eq!(
                event,
                ServerEvent::ItemCreated {
                    item_id: "01".to_string(),
                    status: ItemStatus::Pending,
                }
            );
        }

        #[test]
        fn returns_none_after_clean_eof() {
            let mut stream = event_stream(&[b":keep-alive\n\n"]);

            assert!(block_on(stream.next_event()).is_none());
        }

        #[test]
        fn yields_decode_error_for_malformed_payload() {
            let mut stream = event_stream(&[b"event: item.created\ndata: {not json\n\n"]);

            let err = block_on(stream.next_event()).unwrap().unwrap_err();

            assert!(matches!(err, ClientError::Decode(_)), "unexpected: {err:?}");
        }

        #[test]
        fn continues_after_malformed_payload() {
            let mut stream = event_stream(&[
                b"data: nope\n\n",
                b"data: {\"type\":\"item_deleted\",\"item_id\":\"x\"}\n\n",
            ]);

            let _malformed = block_on(stream.next_event());
            let event = block_on(stream.next_event()).unwrap().unwrap();

            assert_eq!(
                event,
                ServerEvent::ItemDeleted {
                    item_id: "x".to_string()
                }
            );
        }

        #[test]
        fn exposes_last_event_id() {
            let mut stream =
                event_stream(&[b"id: 42\ndata: {\"type\":\"item_deleted\",\"item_id\":\"x\"}\n\n"]);

            let _event = block_on(stream.next_event());

            assert_eq!(stream.last_event_id(), Some("42"));
        }
    }
}
