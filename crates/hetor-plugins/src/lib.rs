//! Sandboxed WASM plugin runtime for hetor.
//!
//! Plugins are `.wasm` files executed by `wasmi` with an explicit, capability-based
//! host interface. A plugin has no access to the file system, network or Telegram
//! client; it can only call the imports below, and privileged imports check the grants.
//!
//! # ABI
//!
//! Exports required from the plugin:
//! - `memory` — linear memory;
//! - `hetor_alloc(len: i32) -> i32` — allocate `len` bytes, return pointer;
//! - `handle(ptr: i32, len: i32) -> i32` — main entry point, `ptr/len` is UTF-8 input.
//!
//! Host imports in module `env`:
//! - `log(ptr: i32, len: i32)` — append a line to the plugin log (always allowed);
//! - `send_message(ptr: i32, len: i32) -> i32` — send a message to the chat where the
//!   plugin was invoked; requires the `send_message` grant, returns `0` on success;
//! - `store_get(key_ptr: i32, key_len: i32, out_ptr: i32, out_cap: i32) -> i32` — copy a
//!   stored value into `out`; requires the `read_store` grant. Returns the full value
//!   length, or a negative error code (`-1` no grant, `-3` key missing, …).

use std::collections::BTreeMap;
use std::path::Path;

use wasmi::{Caller, Engine, Linker, Memory, Module, Store};

pub const PERM_SEND_MESSAGE: &str = "send_message";
pub const PERM_READ_STORE: &str = "read_store";

/// Input passed to a plugin invocation.
#[derive(Clone, Debug, Default)]
pub struct PluginInput {
    pub args: String,
    pub grants: Vec<String>,
    pub store: BTreeMap<String, String>,
}

/// What a plugin produced during execution.
#[derive(Clone, Debug, Default)]
pub struct PluginOutput {
    pub logs: Vec<String>,
    pub messages: Vec<String>,
    pub result: i32,
}

#[derive(Debug, thiserror::Error)]
pub enum PluginError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("wasm error: {0}")]
    Wasm(#[from] wasmi::Error),
    #[error("plugin error: {0}")]
    Other(String),
    #[error("memory error: {0}")]
    Memory(String),
}

struct HostState {
    grants: Vec<String>,
    store: BTreeMap<String, String>,
    logs: Vec<String>,
    messages: Vec<String>,
}

const MAX_IO: usize = 64 * 1024;
const MAX_MESSAGES: usize = 8;
const MAX_MESSAGE_CHARS: usize = 4096;

impl HostState {
    fn has_grant(&self, grant: &str) -> bool {
        self.grants.iter().any(|item| item == grant)
    }
}

fn read_memory(caller: &Caller<'_, HostState>, ptr: i32, len: i32) -> Option<String> {
    if ptr < 0 || len < 0 {
        return None;
    }
    let len = (len as usize).min(MAX_IO);
    let memory = caller.get_export("memory")?.into_memory()?;
    let mut buffer = vec![0u8; len];
    memory.read(caller, ptr as usize, &mut buffer).ok()?;
    Some(String::from_utf8_lossy(&buffer).into_owned())
}

fn link_host(linker: &mut Linker<HostState>) -> Result<(), PluginError> {
    linker
        .func_wrap(
            "env",
            "log",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| {
                if let Some(text) = read_memory(&caller, ptr, len) {
                    let line: String = text.chars().take(500).collect();
                    caller.data_mut().logs.push(line);
                }
            },
        )
        .map_err(|err| PluginError::Other(err.to_string()))?;

    linker
        .func_wrap(
            "env",
            "send_message",
            |mut caller: Caller<'_, HostState>, ptr: i32, len: i32| -> i32 {
                if !caller.data().has_grant(PERM_SEND_MESSAGE) {
                    return -1;
                }
                if caller.data().messages.len() >= MAX_MESSAGES {
                    return -4;
                }
                let Some(text) = read_memory(&caller, ptr, len) else {
                    return -2;
                };
                let text: String = text.chars().take(MAX_MESSAGE_CHARS).collect();
                caller.data_mut().messages.push(text);
                0
            },
        )
        .map_err(|err| PluginError::Other(err.to_string()))?;

    linker
        .func_wrap(
            "env",
            "store_get",
            |mut caller: Caller<'_, HostState>,
             key_ptr: i32,
             key_len: i32,
             out_ptr: i32,
             out_cap: i32|
             -> i32 {
                if !caller.data().has_grant(PERM_READ_STORE) {
                    return -1;
                }
                let Some(key) = read_memory(&caller, key_ptr, key_len) else {
                    return -2;
                };
                let Some(value) = caller.data().store.get(&key).cloned() else {
                    return -3;
                };
                if out_ptr < 0 || out_cap < 0 {
                    return -2;
                }
                let bytes = value.as_bytes();
                let length = bytes.len().min(out_cap as usize).min(MAX_IO);
                let Some(memory) = caller.get_export("memory").and_then(|export| export.into_memory())
                else {
                    return -4;
                };
                if let Err(err) = memory.write(&mut caller, out_ptr as usize, &bytes[..length]) {
                    tracing::debug!("plugin store_get write failed: {err}");
                    return -5;
                }
                bytes.len() as i32
            },
        )
        .map_err(|err| PluginError::Other(err.to_string()))?;

    Ok(())
}

/// Loads and runs a `.wasm` file.
pub fn run_plugin(path: &Path, input: &PluginInput) -> Result<PluginOutput, PluginError> {
    let bytes = std::fs::read(path)?;
    run_wasm(&bytes, input)
}

/// Runs a compiled WASM module against the hetor host ABI.
pub fn run_wasm(bytes: &[u8], input: &PluginInput) -> Result<PluginOutput, PluginError> {
    let engine = Engine::default();
    let module = Module::new(&engine, bytes)?;
    let mut store = Store::new(
        &engine,
        HostState {
            grants: input.grants.clone(),
            store: input.store.clone(),
            logs: Vec::new(),
            messages: Vec::new(),
        },
    );
    let mut linker = <Linker<HostState>>::new(&engine);
    link_host(&mut linker)?;
    let instance = linker.instantiate_and_start(&mut store, &module)?;

    let alloc = instance
        .get_typed_func::<i32, i32>(&store, "hetor_alloc")
        .map_err(|err| PluginError::Other(format!("missing export `hetor_alloc`: {err}")))?;
    let handle = instance
        .get_typed_func::<(i32, i32), i32>(&store, "handle")
        .map_err(|err| PluginError::Other(format!("missing export `handle`: {err}")))?;
    let memory: Memory = instance
        .get_memory(&store, "memory")
        .ok_or_else(|| PluginError::Other("missing export `memory`".to_string()))?;

    let data = input.args.as_bytes();
    let length = data.len().min(MAX_IO);
    let ptr = alloc.call(&mut store, length as i32)?;
    if ptr < 0 {
        return Err(PluginError::Other(format!(
            "hetor_alloc returned invalid pointer {ptr}"
        )));
    }
    memory
        .write(&mut store, ptr as usize, &data[..length])
        .map_err(|err| PluginError::Memory(err.to_string()))?;

    let result = handle.call(&mut store, (ptr, length as i32))?;
    let state = store.into_data();
    Ok(PluginOutput {
        logs: state.logs,
        messages: state.messages,
        result,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal WAT plugin: allocates a fixed 64-byte static buffer and calls log + send_message.
    const SAMPLE_WAT: &str = r#"
        (module
            (import "env" "log" (func $log (param i32 i32)))
            (import "env" "send_message" (func $send (param i32 i32) (result i32)))
            (memory (export "memory") 1)
            (data (i32.const 1024) "hello from plugin")
            (func (export "hetor_alloc") (param i32) (result i32)
                (i32.const 2048))
            (func (export "handle") (param i32 i32) (result i32)
                (drop (call $send (i32.const 1024) (i32.const 17)))
                (call $log (i32.const 1024) (i32.const 5))
                (i32.const 7))
        )
    "#;

    fn sample_input(grants: &[&str]) -> PluginInput {
        PluginInput {
            args: "test".to_string(),
            grants: grants.iter().map(|s| s.to_string()).collect(),
            store: BTreeMap::new(),
        }
    }

    #[test]
    fn runs_plugin_and_collects_output() {
        let wasm = wat::parse_str(SAMPLE_WAT).unwrap();
        let output = run_wasm(&wasm, &sample_input(&[PERM_SEND_MESSAGE])).unwrap();
        assert_eq!(output.result, 7);
        assert_eq!(output.messages, vec!["hello from plugin".to_string()]);
        assert_eq!(output.logs, vec!["hello".to_string()]);
    }

    #[test]
    fn send_message_requires_grant() {
        let wasm = wat::parse_str(SAMPLE_WAT).unwrap();
        let output = run_wasm(&wasm, &sample_input(&[])).unwrap();
        assert!(output.messages.is_empty());
        assert_eq!(output.result, 7);
    }

    #[test]
    fn rejects_module_without_exports() {
        let wasm = wat::parse_str("(module (memory (export \"memory\") 1))").unwrap();
        let error = run_wasm(&wasm, &sample_input(&[])).unwrap_err();
        assert!(error.to_string().contains("hetor_alloc"));
    }
}
