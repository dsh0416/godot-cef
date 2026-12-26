//! Per-browser incoming IPC. All three lanes share arrival order and budgets.
//! Bytes count UTF-8 text and raw binary/CBOR payloads before decoding.

use std::collections::VecDeque;

const MAX_MESSAGES: usize = 1024;
const MAX_BYTES: usize = 16 * 1024 * 1024;
const FRAME_MESSAGES: usize = 64;
const FRAME_BYTES: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum IpcPayload {
    Text(String),
    Binary(Vec<u8>),
    Data(Vec<u8>),
}

impl IpcPayload {
    fn len(&self) -> usize {
        match self {
            Self::Text(text) => text.len(),
            Self::Binary(bytes) | Self::Data(bytes) => bytes.len(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct IpcMessage {
    pub payload: IpcPayload,
    /// Arrival time for the inspector. Disabled builds need no preview or clock read.
    pub timestamp_unix_ms: Option<i64>,
}

#[derive(Debug, Default)]
pub(crate) struct IpcQueue {
    messages: VecDeque<IpcMessage>,
    bytes: usize,
    dropped: u64,
}

impl IpcQueue {
    /// Preflight before copying from CEF. A zero-length text message is valid
    /// when only the byte budget is exhausted.
    pub(crate) fn remaining_bytes(&self) -> Option<usize> {
        (self.messages.len() < MAX_MESSAGES).then_some(MAX_BYTES - self.bytes)
    }

    pub(crate) fn record_drop(&mut self) {
        self.dropped = self.dropped.saturating_add(1);
    }

    /// Repeat the admission check after copying outside the shared event lock.
    /// Drop the newest message so the retained prefix remains in order.
    pub(crate) fn push(&mut self, message: IpcMessage) {
        let size = message.payload.len();
        if self
            .remaining_bytes()
            .is_none_or(|available| size > available)
        {
            self.record_drop();
            return;
        }
        self.bytes += size;
        self.messages.push_back(message);
    }

    /// The first message always fits, so a large payload cannot block the queue.
    /// Leave the tail here to precede any messages arriving during dispatch.
    pub(crate) fn take_frame(&mut self) -> Self {
        let mut frame = Self {
            dropped: std::mem::take(&mut self.dropped),
            ..Self::default()
        };
        while frame.messages.len() < FRAME_MESSAGES
            && let Some(next) = self.messages.front()
        {
            let size = next.payload.len();
            if !frame.messages.is_empty() && frame.bytes + size > FRAME_BYTES {
                break;
            }
            if let Some(message) = self.messages.pop_front() {
                self.bytes -= size;
                frame.bytes += size;
                frame.messages.push_back(message);
            }
        }
        frame
    }

    pub(crate) fn into_parts(self) -> (VecDeque<IpcMessage>, u64) {
        (self.messages, self.dropped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(payload: IpcPayload) -> IpcMessage {
        IpcMessage {
            payload,
            timestamp_unix_ms: None,
        }
    }

    #[test]
    fn interleaved_lanes_keep_order_and_arrival_time() {
        let mut queue = IpcQueue::default();
        let data = || IpcMessage {
            payload: IpcPayload::Data(vec![0x81, 1]),
            timestamp_unix_ms: Some(1234),
        };
        let text = || message(IpcPayload::Text("中文".into()));
        let binary = || message(IpcPayload::Binary(vec![2]));
        queue.push(data());
        queue.push(text());
        queue.push(binary());
        assert_eq!(queue.remaining_bytes(), Some(MAX_BYTES - 9));
        assert_eq!(
            queue.take_frame().into_parts(),
            (VecDeque::from([data(), text(), binary()]), 0)
        );
        assert_eq!(queue.remaining_bytes(), Some(MAX_BYTES));
    }

    #[test]
    fn count_overflow_drops_newest_and_reopens_after_one_frame() {
        let mut queue = IpcQueue::default();
        let numbered = |id: usize| message(IpcPayload::Text(id.to_string()));
        for id in 0..MAX_MESSAGES {
            queue.push(numbered(id));
        }
        assert_eq!(queue.remaining_bytes(), None);
        queue.push(numbered(MAX_MESSAGES));
        queue.push(message(IpcPayload::Text(String::new())));
        let (first, dropped) = queue.take_frame().into_parts();
        assert_eq!(dropped, 2);
        assert_eq!(first.len(), FRAME_MESSAGES);
        assert!(first.into_iter().eq((0..FRAME_MESSAGES).map(numbered)));
        queue.push(numbered(MAX_MESSAGES + 1));
        let (rest, dropped) = queue.into_parts();
        assert_eq!(dropped, 0);
        assert!(
            rest.into_iter().eq((FRAME_MESSAGES..MAX_MESSAGES)
                .chain([MAX_MESSAGES + 1])
                .map(numbered))
        );
    }

    #[test]
    fn byte_budget_never_skips_a_large_head_and_recovers_after_drain() {
        let mut queue = IpcQueue::default();
        queue.push(message(IpcPayload::Binary(vec![0; FRAME_BYTES])));
        queue.push(message(IpcPayload::Binary(vec![
            1;
            MAX_BYTES - FRAME_BYTES
        ])));
        assert_eq!(queue.remaining_bytes(), Some(0));
        queue.push(message(IpcPayload::Text("x".into())));
        let (first, dropped) = queue.take_frame().into_parts();
        assert_eq!(dropped, 1);
        assert_eq!(first.len(), 1);
        assert_eq!(queue.remaining_bytes(), Some(FRAME_BYTES));
        let last = || message(IpcPayload::Text("last".into()));
        queue.push(last());
        let (second, dropped) = queue.take_frame().into_parts();
        assert_eq!(second.len(), 1);
        assert_eq!(dropped, 0);
        assert_eq!(
            queue.take_frame().into_parts(),
            (VecDeque::from([last()]), 0)
        );
        assert_eq!(queue.remaining_bytes(), Some(MAX_BYTES));
    }

    #[test]
    fn exact_frame_boundary_and_overflow_without_a_payload() {
        let mut queue = IpcQueue::default();
        queue.record_drop();
        assert_eq!(queue.take_frame().into_parts(), (VecDeque::new(), 1));
        queue.push(message(IpcPayload::Binary(vec![0; FRAME_BYTES - 1])));
        queue.push(message(IpcPayload::Data(vec![0])));
        queue.push(message(IpcPayload::Text("later".into())));
        assert_eq!(queue.take_frame().into_parts().0.len(), 2);
        assert_eq!(queue.take_frame().into_parts().0.len(), 1);
    }
}
