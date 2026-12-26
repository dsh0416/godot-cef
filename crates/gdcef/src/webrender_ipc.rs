use crate::utils::should_enable_ipc_inspector;
use cef::{
    CefStringUtf16, Frame, ImplBinaryValue, ImplFrame, ImplListValue, ImplProcessMessage,
    ProcessMessage, ValueType,
};
use cef_app::ipc_contract::{
    ROUTE_IME_CARET_POSITION, ROUTE_IPC_BINARY_RENDERER_TO_GODOT, ROUTE_IPC_DATA_RENDERER_TO_GODOT,
    ROUTE_IPC_RENDERER_TO_GODOT, ROUTE_TRIGGER_IME,
};

use crate::browser::{ImeCompositionRange, ImeEnableEvent, unix_timestamp_ms};
use crate::ipc_queue::{IpcMessage, IpcPayload};
use crate::webrender::ClientIpcQueues;

pub(crate) fn on_process_message_received(
    frame: Option<&mut Frame>,
    message: Option<&mut ProcessMessage>,
    ipc: &ClientIpcQueues,
) -> i32 {
    let Some(message) = message else { return 0 };
    let route = CefStringUtf16::from(&message.name()).to_string();

    let route = route.as_str();
    if !matches!(
        route,
        ROUTE_IPC_RENDERER_TO_GODOT
            | ROUTE_IPC_BINARY_RENDERER_TO_GODOT
            | ROUTE_IPC_DATA_RENDERER_TO_GODOT
            | ROUTE_TRIGGER_IME
            | ROUTE_IME_CARET_POSITION
    ) {
        return 0;
    }

    // Standalone resources have no inbound IPC or IME consumers. Avoid even
    // fetching CEF's argument list for these browsers or a full IPC queue.
    let available = {
        let Ok(queues) = ipc.event_queues.lock() else {
            return 0;
        };
        if !queues.node_events {
            return 1;
        }
        queues.ipc.remaining_bytes()
    };

    match route {
        ROUTE_TRIGGER_IME => {
            if let Some(args) = message.argument_list()
                && let Some(frame) = frame
            {
                let event = ImeEnableEvent {
                    enabled: args.bool(0) != 0,
                    focused_node: args.bool(1) != 0,
                    requires_key_event_commit: frame.is_main() == 0 && args.bool(2) != 0,
                    frame_id: CefStringUtf16::from(&frame.identifier()).to_string(),
                };
                if let Ok(mut queues) = ipc.event_queues.lock() {
                    queues.notify(|q| &mut q.ime_enables, event);
                }
            }
        }
        ROUTE_IME_CARET_POSITION => {
            if let Some(args) = message.argument_list() {
                let x = args.int(0);
                let y = args.int(1);
                let height = args.int(2);
                if let Ok(mut queues) = ipc.event_queues.lock() {
                    queues.ime_composition_range = Some(ImeCompositionRange {
                        caret_x: x,
                        caret_y: y,
                        caret_height: height,
                    });
                }
            }
        }
        _ => {
            let timestamp_unix_ms = should_enable_ipc_inspector().then(unix_timestamp_ms);
            let payload = available.and_then(|limit| read_payload(route, message, limit));
            if let Ok(mut queues) = ipc.event_queues.lock() {
                if let Some(payload) = payload {
                    queues.ipc.push(IpcMessage {
                        payload,
                        timestamp_unix_ms,
                    });
                } else {
                    queues.ipc.record_drop();
                }
            }
        }
    }
    1
}

fn read_payload(route: &str, message: &ProcessMessage, available: usize) -> Option<IpcPayload> {
    let args = message.argument_list()?;
    match route {
        ROUTE_IPC_RENDERER_TO_GODOT if args.get_type(0) == ValueType::STRING => {
            let value = args.string(0);
            // Borrow the UTF-16 units for the lifetime of 'value'. Converting
            // the userfree string directly to CefStringUtf16 would copy it.
            let raw: Option<&cef::sys::cef_string_utf16_t> = (&value).into();
            let borrowed = raw.copied().map(CefStringUtf16::from).unwrap_or_default();
            read_text(borrowed.as_slice().unwrap_or_default(), available).map(IpcPayload::Text)
        }
        ROUTE_IPC_BINARY_RENDERER_TO_GODOT | ROUTE_IPC_DATA_RENDERER_TO_GODOT => {
            let binary = args.binary(0)?;
            let size = binary.size();
            let typed = route == ROUTE_IPC_DATA_RENDERER_TO_GODOT;
            if size == 0
                || size > available
                || (typed && size > crate::ipc_data::max_ipc_data_bytes())
            {
                return None;
            }
            let mut buffer = vec![0; size];
            if binary.data(Some(&mut buffer), 0) != size {
                return None;
            }
            Some(if typed {
                IpcPayload::Data(buffer)
            } else {
                IpcPayload::Binary(buffer)
            })
        }
        _ => None,
    }
}

fn read_text(units: &[u16], available: usize) -> Option<String> {
    // Even ASCII needs at least one byte per input code unit. Measure the
    // encoded size before allocating to account for non-ASCII text exactly.
    if units.len() > available {
        return None;
    }
    let chars = char::decode_utf16(units.iter().copied())
        .map(|ch| ch.unwrap_or(char::REPLACEMENT_CHARACTER));
    let size = chars.clone().map(char::len_utf8).sum::<usize>();
    if size > available {
        return None;
    }
    let mut text = String::with_capacity(size);
    text.extend(chars);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_uses_utf8_byte_budget_including_surrogate_pairs() {
        let units: Vec<_> = "x中😀".encode_utf16().collect();
        assert_eq!(read_text(&units, 8).as_deref(), Some("x中😀"));
        assert_eq!(read_text(&units, 7), None);
        assert_eq!(read_text(&[0xD800], 2), None);
        assert_eq!(read_text(&[], 0), Some(String::new()));
    }

    #[test]
    fn payloads_are_checked_before_copying_and_cbor_stays_opaque() {
        crate::dialogs::ensure_cef_exports_for_tests();
        // CEF requires a negotiated API version before constructing messages.
        cef::api_hash(cef::sys::CEF_API_VERSION_LAST, 0);
        let route = CefStringUtf16::from(ROUTE_IPC_RENDERER_TO_GODOT);
        let message = cef::process_message_create(Some(&route));
        assert!(message.is_some());
        let Some(message) = message else { return };
        let args = message.argument_list();
        assert!(args.is_some());
        let Some(args) = args else { return };
        assert_ne!(args.set_string(0, Some(&CefStringUtf16::from("中😀"))), 0);
        assert_eq!(read_payload(ROUTE_IPC_RENDERER_TO_GODOT, &message, 6), None);
        assert_eq!(
            read_payload(ROUTE_IPC_RENDERER_TO_GODOT, &message, 7),
            Some(IpcPayload::Text("中😀".into()))
        );
        let bytes = [0xff, 0xff];
        let binary = cef::binary_value_create(Some(&bytes));
        assert!(binary.is_some());
        let Some(mut binary) = binary else { return };
        assert_ne!(args.set_binary(0, Some(&mut binary)), 0);
        assert_eq!(
            read_payload(ROUTE_IPC_BINARY_RENDERER_TO_GODOT, &message, 1),
            None
        );
        assert_eq!(
            read_payload(ROUTE_IPC_BINARY_RENDERER_TO_GODOT, &message, 2),
            Some(IpcPayload::Binary(bytes.to_vec()))
        );
        assert_eq!(
            read_payload(ROUTE_IPC_DATA_RENDERER_TO_GODOT, &message, 2),
            Some(IpcPayload::Data(bytes.to_vec()))
        );
    }
}
