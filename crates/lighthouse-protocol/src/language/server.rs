use std::{
    any::Any,
    io::{BufRead, Write},
    panic::{AssertUnwindSafe, catch_unwind},
};

use serde_json::value::RawValue;
use thiserror::Error;

use crate::{
    CLASSIFY, CreateFineTuningJobRequest, EDIT, EXIT, EditParams, EditResult, ErrorObject,
    FineTuningJob, FrameError, INDEX, INITIALIZE, IndexParams, IndexResult, InitializeParams,
    InitializeResult, Message, SHUTDOWN, SystemOneRequest, SystemOneResponse, TRAIN, VERSION,
    read_message, write_message, written,
};

/// The methods of a plugin. An `Err` becomes a failed-request response; the
/// plugin stays usable. [`serve`] refuses an `initialize` of another protocol
/// version before the handler sees it.
///
/// A handler that panics is answered with an internal error and the loop
/// carries on, but the handler's state may then be inconsistent (a panic can
/// leave a half-updated cache or index). A host should treat the batch as
/// incomplete and may restart the plugin rather than trust later answers.
pub trait Handler {
    fn initialize(&mut self, params: InitializeParams) -> Result<InitializeResult, ErrorObject>;
    /// Indexes the files of one language; a plugin that indexes none has no
    /// fragment to report.
    fn index(&mut self, _params: IndexParams) -> Result<IndexResult, ErrorObject> {
        Ok(IndexResult::default())
    }
    /// Puts subjects to a model; a language plugin offers no model.
    fn classify(&mut self, _params: SystemOneRequest) -> Result<SystemOneResponse, ErrorObject> {
        Err("this plugin offers no model".into())
    }
    /// Runs an agent in a directory; only a model that edits files offers it.
    fn edit(&mut self, _params: EditParams) -> Result<EditResult, ErrorObject> {
        Err("this plugin runs no agent".into())
    }
    /// Fits a model; only a model that learns from labels offers it.
    fn train(&mut self, _params: CreateFineTuningJobRequest) -> Result<FineTuningJob, ErrorObject> {
        Err("this plugin does not train".into())
    }
}

/// Why [`serve`] ended without a clean `shutdown` and `exit`.
#[derive(Debug, Error)]
pub enum ServeError {
    #[error("input closed before exit")]
    Closed,
    #[error("exit before shutdown")]
    ExitWithoutShutdown,
    #[error(transparent)]
    Frame(#[from] FrameError),
}

/// Answers requests from `reader` on `writer` until the host sends `exit`,
/// each with what `handler` gives for its method. A request other than
/// `initialize` before a successful one is refused; see [`respond`] for how a
/// session ends.
pub fn serve(
    reader: impl BufRead,
    writer: impl Write,
    handler: &mut impl Handler,
) -> Result<(), ServeError> {
    let mut initialized = false;
    respond(reader, writer, |method, request| match method {
        INITIALIZE => {
            let result = request.handle(|p| initialize(handler, p));
            initialized |= result.is_ok();
            result
        }
        _ if !initialized => Err(ErrorObject::not_initialized(format!(
            "`{method}` before `initialize`"
        ))),
        INDEX => request.handle(|p| handler.index(p)),
        CLASSIFY => request.handle(|p| handler.classify(p)),
        TRAIN => request.handle(|p| handler.train(p)),
        EDIT => request.handle(|p| handler.edit(p)),
        SHUTDOWN => written(()),
        other => Err(ErrorObject::method_not_found(format!(
            "unknown method {other}"
        ))),
    })
}

/// The loop of one JSON-RPC connection: answers each request from `reader` on
/// `writer` with what `answer` gives for its method, until the peer sends
/// `exit`. Returns `Ok` after an answered `shutdown` followed by `exit`, or by
/// the input closing (a peer that went away after asking to stop). Input that
/// closes before `shutdown` is [`ServeError::Closed`]; a malformed message is
/// answered with a parse error and ends the loop; an `answer` that panics is
/// answered with an internal error and the loop carries on. The loop knows
/// framing and `shutdown` and `exit` only.
pub fn respond(
    mut reader: impl BufRead,
    mut writer: impl Write,
    mut answer: impl FnMut(&str, Message) -> Result<Box<RawValue>, ErrorObject>,
) -> Result<(), ServeError> {
    let mut shutdown = false;
    loop {
        let mut message = match read_message(&mut reader) {
            Ok(Some(message)) => message,
            Ok(None) if shutdown => return Ok(()),
            Ok(None) => return Err(ServeError::Closed),
            Err(error) => {
                let failure = Message::failure(None, ErrorObject::parse_error(error.to_string()));
                write_message(&mut writer, &failure)?;
                return Err(error.into());
            }
        };
        let Some(method) = message.method.take() else {
            continue;
        };
        if method == EXIT {
            return if shutdown {
                Ok(())
            } else {
                Err(ServeError::ExitWithoutShutdown)
            };
        }
        let id = message.id.take();
        let outcome = catch_unwind(AssertUnwindSafe(|| answer(&method, message)))
            .unwrap_or_else(|panic| Err(panicked(panic.as_ref())));
        shutdown |= method == SHUTDOWN && outcome.is_ok();
        if let Some(id) = id {
            let reply = match outcome {
                Ok(value) => Message::response(id, value).expect("a value serializes"),
                Err(error) => Message::failure(Some(id), error),
            };
            write_message(&mut writer, &reply)?;
        }
    }
}

fn panicked(panic: &(dyn Any + Send)) -> ErrorObject {
    let text = panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown".to_owned());
    ErrorObject::internal(format!("panic: {text}"))
}

/// The handshake: peers must speak the same protocol version exactly.
fn initialize(
    handler: &mut impl Handler,
    params: InitializeParams,
) -> Result<InitializeResult, ErrorObject> {
    if params.protocol_version != VERSION {
        return Err(format!(
            "host speaks protocol {}, this plugin speaks {VERSION}",
            params.protocol_version
        )
        .into());
    }
    handler.initialize(params)
}
