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
    use super::*;

    struct ChunkStream(VecDeque<Bytes>);

    impl Stream for ChunkStream {
        type Item = reqwest::Result<Bytes>;

        fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            Poll::Ready(self.get_mut().0.pop_front().map(Ok))
        }
    }

    #[test]
    fn frames_do_not_depend_on_line_endings_or_chunk_boundaries() {
        type Frame<'a> = (Option<&'a str>, &'a str, Option<&'a str>);
        let cases: [(&str, &[Frame<'_>]); 12] = [
            (
                "event: item.created\ndata: {\"a\":1}\n\n",
                &[(Some("item.created"), "{\"a\":1}", None)],
            ),
            (
                "event: ping\r\ndata: a\r\ndata: b\r\n\r\n",
                &[(Some("ping"), "a\nb", None)],
            ),
            ("data: hello\r\r", &[(None, "hello", None)]),
            (
                "data: caf\u{e9} \u{1f600}\n\n",
                &[(None, "caf\u{e9} \u{1f600}", None)],
            ),
            (
                ":keep-alive\n\n:another\ndata: real\n\n",
                &[(None, "real", None)],
            ),
            (
                "data: first\ndata:second\ndata\n\n",
                &[(None, "first\nsecond\n", None)],
            ),
            ("data:  padded\n\n", &[(None, " padded", None)]),
            ("event: lonely\n\ndata: next\n\n", &[(None, "next", None)]),
            (
                "event: one\ndata: a\n\ndata: b\n\ndata: partial",
                &[(Some("one"), "a", None), (None, "b", None)],
            ),
            ("\u{feff}data: x\n\n", &[(None, "x", None)]),
            (
                "id: 7\ndata: a\n\ndata: b\n\n",
                &[(None, "a", Some("7")), (None, "b", Some("7"))],
            ),
            ("id: a\0b\ndata: x\n\n", &[(None, "x", None)]),
        ];
        for (input, expected) in cases {
            for size in 1..=input.len() {
                let mut decoder = SseDecoder::default();
                let mut frames = VecDeque::new();
                for chunk in input.as_bytes().chunks(size) {
                    decoder.feed(chunk, &mut frames);
                }
                let frames: Vec<Frame<'_>> = frames
                    .iter()
                    .map(|frame| (frame.event.as_deref(), &*frame.data, frame.id.as_deref()))
                    .collect();
                assert_eq!(frames, expected, "{input:?} in chunks of {size}");
            }
        }
    }

    #[tokio::test]
    async fn malformed_payloads_do_not_end_the_stream_or_lose_reconnection_state() {
        let chunks: [&'static [u8]; 2] = [
            b"retry: 2500\nretry: soon\nid: 42\ndata: {nope\n\n",
            b"data: {\"type\":\"item_deleted\",\"item_id\":\"x\"}\n\n",
        ];
        let mut stream = EventStream::new(ChunkStream(chunks.map(Bytes::from_static).into()));

        let malformed = stream.next_event().await.unwrap().unwrap_err();
        assert!(
            matches!(malformed, ClientError::Decode(_)),
            "unexpected: {malformed:?}"
        );
        assert_eq!(
            stream.next_event().await.unwrap().unwrap(),
            ServerEvent::ItemDeleted {
                item_id: "x".to_string()
            }
        );
        assert!(stream.next_event().await.is_none());
        assert_eq!(
            (stream.last_event_id(), stream.retry_ms()),
            (Some("42"), Some(2500))
        );
    }
}
