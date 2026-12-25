use std::io::{self, BufRead, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, value::RawValue};
use thiserror::Error;

const JSONRPC: &str = "2.0";
const MAX_BODY: usize = 256 * 1024 * 1024;

const PARSE_ERROR: i64 = -32700;
const METHOD_NOT_FOUND: i64 = -32601;
const INVALID_PARAMS: i64 = -32602;
const INTERNAL_ERROR: i64 = -32603;
/// LSP: the request was valid and its handler could not do the job.
const REQUEST_FAILED: i64 = -32803;
/// LSP: a request arrived before `initialize`.
const SERVER_NOT_INITIALIZED: i64 = -32002;

/// Why a message could not be read or written; the stream is unusable after
/// any variant but a clean end of input.
#[derive(Debug, Error)]
pub enum FrameError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error("malformed header: {0}")]
    Header(String),
    #[error("message of {0} bytes exceeds the {MAX_BODY} byte limit")]
    TooLarge(usize),
    #[error("malformed message: {0}")]
    Json(#[from] serde_json::Error),
}

/// One JSON-RPC 2.0 message: a request or notification (`method`), or a
/// response (`result` or `error`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub jsonrpc: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Id>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub params: Option<Value>,
    /// Kept as written: a result can nest deeper than one decoder reads, and
    /// its reader decides how deep it follows each part.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<Box<RawValue>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorObject>,
}

impl Message {
    /// A request with `params` serialized; fails only if they do not serialize.
    pub fn request(
        id: i64,
        method: &str,
        params: impl Serialize,
    ) -> Result<Self, serde_json::Error> {
        Ok(Self {
            id: Some(Id::Number(id)),
            method: Some(method.to_owned()),
            params: Some(serde_json::to_value(params)?),
            ..Self::empty()
        })
    }

    /// A request without id: the peer must not answer it.
    pub fn notification(method: &str) -> Self {
        Self {
            method: Some(method.to_owned()),
            ..Self::empty()
        }
    }

    /// A successful response with `result` serialized; fails only if it does not serialize.
    pub fn response(id: Id, result: impl Serialize) -> Result<Self, serde_json::Error> {
        Ok(Self {
            id: Some(id),
            result: Some(serde_json::value::to_raw_value(&result)?),
            ..Self::empty()
        })
    }

    /// An error response; `id` is `None` when the request could not be read.
    pub fn failure(id: Option<Id>, error: ErrorObject) -> Self {
        Self {
            id,
            error: Some(error),
            ..Self::empty()
        }
    }

    /// Deserializes `result` of a response; an `error` response is returned
    /// as the `Err` side.
    pub fn into_result<T: DeserializeOwned>(
        self,
    ) -> Result<Result<T, ErrorObject>, serde_json::Error> {
        if let Some(error) = self.error {
            return Ok(Err(error));
        }
        serde_json::from_str(self.result.as_deref().map_or("null", RawValue::get)).map(Ok)
    }

    /// The result of this request when `run` answers it, given its params.
    /// Params that are not `P` are refused, and so is a result that does not
    /// serialize.
    pub fn handle<P: DeserializeOwned, R: Serialize>(
        self,
        run: impl FnOnce(P) -> Result<R, ErrorObject>,
    ) -> Result<Box<RawValue>, ErrorObject> {
        let params = self
            .into_params()
            .map_err(|e| ErrorObject::invalid_params(e.to_string()))?;
        written(run(params)?)
    }

    /// Deserializes `params`; absent params read as JSON `null`.
    pub fn into_params<T: DeserializeOwned>(self) -> Result<T, serde_json::Error> {
        serde_json::from_value(self.params.unwrap_or(Value::Null))
    }

    fn empty() -> Self {
        Self {
            jsonrpc: JSONRPC.to_owned(),
            id: None,
            method: None,
            params: None,
            result: None,
            error: None,
        }
    }
}

/// JSON-RPC error carried by a failed response, and what a handler fails
/// with: a message turned into one is a failed request, and `data` holds the
/// body of the error behind it when there is one (an API's own error object).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorObject {
    pub code: i64,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<Value>,
}

impl ErrorObject {
    /// The message could not be read.
    pub(super) fn parse_error(message: impl Into<String>) -> Self {
        Self::new(PARSE_ERROR, message)
    }

    /// A request before `initialize` was answered.
    pub(super) fn not_initialized(message: impl Into<String>) -> Self {
        Self::new(SERVER_NOT_INITIALIZED, message)
    }

    /// The method is not one this side answers.
    pub fn method_not_found(message: impl Into<String>) -> Self {
        Self::new(METHOD_NOT_FOUND, message)
    }

    /// The params are not those of the method.
    pub(super) fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(INVALID_PARAMS, message)
    }

    /// Answering failed inside this side.
    pub(super) fn internal(message: impl Into<String>) -> Self {
        Self::new(INTERNAL_ERROR, message)
    }

    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }

    /// A failed request with the error body of the API that caused it.
    pub fn with_data(message: impl Into<String>, data: Value) -> Self {
        Self {
            data: Some(data),
            ..Self::from(message.into())
        }
    }
}

impl From<String> for ErrorObject {
    fn from(message: String) -> Self {
        Self::new(REQUEST_FAILED, message)
    }
}

impl From<&str> for ErrorObject {
    fn from(message: &str) -> Self {
        message.to_owned().into()
    }
}

/// Request id chosen by the sender and echoed in the response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Id {
    Number(i64),
    Text(String),
}

/// `value` as the result of a response: written once, and never read back, so
/// that what it holds may nest as deep as it does.
pub fn written(value: impl Serialize) -> Result<Box<RawValue>, ErrorObject> {
    serde_json::value::to_raw_value(&value).map_err(|e| ErrorObject::internal(e.to_string()))
}

/// Reads one `Content-Length` framed message; `None` at a clean end of input.
pub fn read_message(reader: &mut impl BufRead) -> Result<Option<Message>, FrameError> {
    let mut length = None;
    let mut first = true;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return if first {
                Ok(None)
            } else {
                Err(FrameError::Header("input ended inside a header".to_owned()))
            };
        }
        first = false;
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(FrameError::Header(line.to_owned()));
        };
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(
                value
                    .trim()
                    .parse::<usize>()
                    .map_err(|_| FrameError::Header(line.to_owned()))?,
            );
        }
    }
    let length = length.ok_or_else(|| FrameError::Header("missing Content-Length".to_owned()))?;
    if length > MAX_BODY {
        return Err(FrameError::TooLarge(length));
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

/// Writes one `Content-Length` framed message and flushes, so the peer can read it at once.
pub fn write_message(writer: &mut impl Write, message: &Message) -> Result<(), FrameError> {
    let body = serde_json::to_vec(message)?;
    write!(writer, "Content-Length: {}\r\n\r\n", body.len())?;
    writer.write_all(&body)?;
    writer.flush()?;
    Ok(())
}
