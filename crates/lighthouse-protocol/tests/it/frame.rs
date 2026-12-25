use std::io::Cursor;

use lighthouse_protocol::{ErrorObject, FrameError, Id, Message, read_message, write_message};
use serde_json::{Value, json};

fn roundtrip(message: &Message) -> Message {
    let mut bytes = Vec::new();
    write_message(&mut bytes, message).unwrap();
    read_message(&mut Cursor::new(bytes)).unwrap().unwrap()
}

/// What `message` says, to compare two.
fn said(message: &Message) -> Value {
    serde_json::to_value(message).unwrap()
}

#[test]
fn messages_roundtrip_through_content_length_framing() {
    let request = Message::request(7, "index", json!({ "files": [] })).unwrap();
    assert_eq!(said(&roundtrip(&request)), said(&request));
    let response = Message::response(Id::Number(7), json!({ "ok": true })).unwrap();
    assert_eq!(said(&roundtrip(&response)), said(&response));
    let note = Message::notification("exit");
    assert_eq!(said(&roundtrip(&note)), said(&note));
}

#[test]
fn frames_carry_a_byte_length_and_survive_multibyte_text() {
    let message = Message::response(Id::Text("é".to_owned()), json!("日本語")).unwrap();
    let mut bytes = Vec::new();
    write_message(&mut bytes, &message).unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    let (header, body) = text.split_once("\r\n\r\n").unwrap();
    assert_eq!(header, format!("Content-Length: {}", body.len()));
    assert_eq!(said(&roundtrip(&message)), said(&message));
}

#[test]
fn consecutive_messages_are_read_in_order_then_none() {
    let mut bytes = Vec::new();
    for n in 1..=2 {
        write_message(&mut bytes, &Message::request(n, "a", ()).unwrap()).unwrap();
    }
    let mut reader = Cursor::new(bytes);
    assert_eq!(
        read_message(&mut reader).unwrap().unwrap().id,
        Some(Id::Number(1))
    );
    assert_eq!(
        read_message(&mut reader).unwrap().unwrap().id,
        Some(Id::Number(2))
    );
    assert!(read_message(&mut reader).unwrap().is_none());
}

#[test]
fn malformed_input_is_an_error_not_a_panic() {
    let read = |text: &str| read_message(&mut Cursor::new(text.as_bytes().to_vec()));
    assert!(matches!(
        read("Content-Type: x\r\n\r\n{}"),
        Err(FrameError::Header(_))
    ));
    assert!(matches!(
        read("Content-Length: nope\r\n\r\n"),
        Err(FrameError::Header(_))
    ));
    assert!(matches!(
        read("Content-Length: 3\r\n\r\n{]"),
        Err(FrameError::Io(_))
    ));
    assert!(matches!(
        read("Content-Length: 2\r\n\r\n{]"),
        Err(FrameError::Json(_))
    ));
    assert!(matches!(
        read("Content-Length: 999999999999\r\n\r\n"),
        Err(FrameError::TooLarge(_))
    ));
    assert!(matches!(
        read("Content-Length: 5\r\n"),
        Err(FrameError::Header(_))
    ));
}

#[test]
fn error_responses_come_back_on_the_err_side() {
    let failure = Message::failure(
        Some(Id::Number(1)),
        ErrorObject {
            code: -32601,
            message: "nope".to_owned(),
            data: None,
        },
    );
    let result = roundtrip(&failure)
        .into_result::<serde_json::Value>()
        .unwrap();
    assert_eq!(result.unwrap_err().code, -32601);
}

#[test]
fn message_into_params_reads_absent_params_as_null() {
    let request = Message::request(1, "m", json!({ "n": 2 })).unwrap();
    let params: serde_json::Value = request.into_params().unwrap();
    assert_eq!(params, json!({ "n": 2 }));

    let absent: Option<u8> = Message::notification("exit").into_params().unwrap();
    assert_eq!(absent, None);
    assert!(Message::notification("exit").into_params::<u8>().is_err());
}

#[test]
fn a_failure_carries_the_error_body_as_data() {
    let body = json!({ "error": { "type": "rate_limit" } });
    let failure = Message::failure(
        Some(Id::Number(2)),
        ErrorObject::with_data("busy", body.clone()),
    );
    let error = roundtrip(&failure)
        .into_result::<serde_json::Value>()
        .unwrap()
        .unwrap_err();
    assert_eq!(error.data, Some(body));
}

#[test]
fn handle_gives_the_params_and_refuses_those_of_another_shape() {
    let doubled = Message::request(1, "double", 21)
        .unwrap()
        .handle(|n: i64| Ok(n * 2));
    let refused = Message::request(2, "double", "no number")
        .unwrap()
        .handle(|n: i64| Ok(n * 2));

    assert_eq!(doubled.unwrap().get(), "42");
    assert_eq!(refused.unwrap_err().code, -32602);
}

#[test]
fn method_not_found_is_the_json_rpc_error_of_an_unknown_method() {
    let error = ErrorObject::method_not_found("no such method");

    assert_eq!(
        (error.code, error.message.as_str()),
        (-32601, "no such method")
    );
}

#[test]
fn a_result_that_nests_deeper_than_a_decoder_reads_is_still_read() {
    let depth = 100_000;
    let body = format!(
        r#"{{"jsonrpc":"2.0","id":1,"result":{}{}}}"#,
        "[".repeat(depth),
        "]".repeat(depth)
    );
    let framed = format!("Content-Length: {}\r\n\r\n{body}", body.len());

    let message = read_message(&mut Cursor::new(framed)).unwrap().unwrap();

    assert_eq!(message.id, Some(Id::Number(1)));
}
