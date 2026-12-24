//! A bare protocol client: drives a plugin process without the host adapter,
//! so tests see exactly what the plugin put on the wire. Every result a test
//! reads is held to the protocol schema with no other fields allowed: the host
//! ignores a field it does not know, a plugin of this repository sends none.

pub(crate) mod model;

use std::{
    io::BufReader,
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use lighthouse_protocol::{self as wire, Message, read_message, write_message};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

/// Why `result` is not what the schema lets `method` answer, fields it does
/// not name included; a method the schema does not list is not checked.
pub(crate) fn outside_schema(method: &str, result: &Value) -> Option<String> {
    let mut schema = lighthouse_protocol::schema();
    let call = schema["properties"][method]["$ref"].as_str()?.to_owned();
    for definition in schema["$defs"].as_object_mut()?.values_mut() {
        if definition.get("properties").is_some() {
            definition["unevaluatedProperties"] = json!(false);
        }
    }
    let answer = json!({
        "$schema": schema["$schema"],
        "$ref": format!("{call}/properties/result"),
        "$defs": schema["$defs"],
    });
    let validator = jsonschema::validator_for(&answer).expect("the protocol schema compiles");
    let errors: Vec<String> = validator
        .iter_errors(result)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect();
    (!errors.is_empty()).then(|| errors.join("\n"))
}

pub(crate) struct Plugin {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    next: i64,
    /// The method of the request that waits for its reply.
    asked: Option<String>,
}

impl Plugin {
    /// Starts the binary listed in the manifest of the plugin directory.
    pub(crate) fn start(dir: &Path, root: &Path) -> Self {
        let runtime = lighthouse_rpc::load(dir)
            .unwrap()
            .resource
            .spec
            .runtime
            .unwrap();
        let mut child = Command::new(dir.join(&runtime.command))
            .args(&runtime.args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        Self {
            stdin: child.stdin.take().unwrap(),
            stdout: BufReader::new(child.stdout.take().unwrap()),
            child,
            next: 1,
            asked: None,
        }
    }

    pub(crate) fn raw(&mut self, text: &str) {
        use std::io::Write;
        self.stdin.write_all(text.as_bytes()).unwrap();
        self.stdin.flush().unwrap();
    }

    /// Sends one message as it is, whatever the plugin makes of it.
    pub(crate) fn send(&mut self, message: &Message) {
        if message.id.is_some() {
            self.asked.clone_from(&message.method);
        }
        write_message(&mut self.stdin, message).unwrap();
    }

    pub(crate) fn read(&mut self) -> Option<Message> {
        let reply = read_message(&mut self.stdout).unwrap()?;
        let asked = self.asked.take();
        if let (Some(method), Some(result)) = (asked, &reply.result) {
            let outside = outside_schema(&method, result);
            assert!(
                outside.is_none(),
                "{method} answered outside the protocol schema:\n{}",
                outside.unwrap_or_default()
            );
        }
        Some(reply)
    }

    /// Sends a request and returns the whole response.
    pub(crate) fn request(&mut self, method: &str, params: impl Serialize) -> Message {
        let id = self.next;
        self.next += 1;
        self.send(&Message::request(id, method, params).unwrap());
        self.read().expect("a response")
    }

    pub(crate) fn call<R: DeserializeOwned>(&mut self, method: &str, params: impl Serialize) -> R {
        self.request(method, params)
            .into_result()
            .unwrap()
            .unwrap_or_else(|e| panic!("{method} failed: {}", e.message))
    }

    pub(crate) fn initialize(&mut self, root: &Path) -> wire::InitializeResult {
        self.call(
            wire::INITIALIZE,
            wire::InitializeParams {
                protocol_version: wire::VERSION.to_owned(),
                client_info: wire::Implementation {
                    name: "conformance".to_owned(),
                    version: "0".to_owned(),
                },
                workspace_folders: vec![wire::WorkspaceFolder::at(root).unwrap()],
            },
        )
    }

    /// Closes the plugin's input and returns its exit code.
    pub(crate) fn close(self) -> Option<i32> {
        let Self {
            stdin, mut child, ..
        } = self;
        drop(stdin);
        child.wait().unwrap().code()
    }

    /// Shuts the plugin down the way hosts do and returns its exit code.
    pub(crate) fn finish(mut self) -> Option<i32> {
        let shutdown = self.request(wire::SHUTDOWN, ());
        assert!(shutdown.error.is_none());
        write_message(&mut self.stdin, &Message::notification(wire::EXIT)).unwrap();
        self.child.wait().unwrap().code()
    }
}
