//! The SDK for GL-Link **router extensions**: programs that gllinkd runs on the router, one
//! process each, talking JSON-RPC 2.0 over stdin and stdout, one message a line (host API 2).
//! The guide is `docs/router-extensions.md` in this repository.
//!
//! ```no_run
//! use gllink_router_ext::{json, Rpc};
//!
//! let (rpc, commands) = Rpc::start("Hello", "1.0.0");
//! rpc.declare(json!([{"id": "on", "kind": "switch", "name": "Hello"}]));
//! rpc.state(json!({"on": false}));
//! rpc.status("Ready");
//! for cmd in commands {
//!     // A set or a press from an app, a shortcut or the router's screen: answer within 10 s.
//!     let on = cmd.value.as_bool().unwrap_or(false);
//!     rpc.state(json!({"on": on}));
//!     rpc.answer(cmd.id, Ok(()));
//! }
//! ```
//!
//! - gllinkd's requests `initialize` and `ping` are answered here; `shutdown`, or gllinkd
//!   going away, ends the process.
//! - `entity.set` and `entity.press` arrive as [`Command`]s; answer each with [`Rpc::answer`].
//! - What the extension asks gllinkd ([`Rpc::request`]) is checked against its manifest's
//!   permissions: `router.uci.show|get|set|add|delete`, `router.service`, `router.run`,
//!   `store.get|set`.
//! - Words in any language (host API 2): the bundle's `locales/<lang>.json` hold what it says,
//!   keyed by its English, and gllinkd words each answer in the language its viewer asked for.
//!   Text with values goes as [`t`]: `rpc.status_words(t("%lld nodes", [json!(12)]))`.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use serde_json::{json, Map, Value};

/// The host API this SDK speaks; a manifest's `host_api`. 2 adds words in any language: a
/// bundle's `locales/`, and [`t`] where a string goes. gllinkd before 0.59 offers 1, and
/// refuses an extension that asks for 2.
pub const HOST_API: u32 = 2;

/// Text with values, worded in each viewer's language (host API 2): `key` is its English with
/// Apple's format specifiers (`%@`, `%lld`, `%1$@`, `%%`), looked up in the bundle's
/// `locales/<lang>.json`; the first number picks a plural form. A value may itself be a `t()`.
/// It goes anywhere a string would: an entity's `name`, `detail`, `confirm`, `placeholder` or
/// `section`, a reading's value, a card's `title`, the status.
///
/// ```
/// use gllink_router_ext::{json, t};
/// assert_eq!(
///     t("Running · %@", [t("Rule", [])]),
///     json!({"key": "Running · %@", "args": [{"key": "Rule", "args": []}]})
/// );
/// ```
pub fn t(key: &str, args: impl IntoIterator<Item = Value>) -> Value {
    json!({"key": key, "args": args.into_iter().collect::<Vec<_>>()})
}

/// A set or a press from gllinkd, to answer with [`Rpc::answer`] once handled.
#[derive(Debug, Clone, PartialEq)]
pub struct Command {
    /// The request's id, to answer it by.
    pub id: Value,
    /// `entity.set` or `entity.press`.
    pub method: String,
    /// The entity's id.
    pub entity: String,
    /// The value for a set (a bool for a switch, a string for a choice or text); null for a
    /// press.
    pub value: Value,
}

impl Command {
    pub fn is_set(&self) -> bool {
        self.method == "entity.set"
    }

    pub fn is_press(&self) -> bool {
        self.method == "entity.press"
    }
}

type Waiting = Mutex<HashMap<u64, Sender<Result<Value, String>>>>;

/// The extension's end of the protocol.
pub struct Rpc {
    name: String,
    version: String,
    out: Mutex<Box<dyn Write + Send>>,
    next: AtomicU64,
    waiting: Waiting,
    /// What gllinkd said of the router at `initialize`.
    router: Mutex<Value>,
}

impl Rpc {
    /// Starts on stdin and stdout: a thread reads gllinkd's messages. The process exits when
    /// gllinkd says `shutdown` or goes away.
    pub fn start(name: &str, version: &str) -> (Arc<Self>, Receiver<Command>) {
        Self::open(
            name,
            version,
            std::io::BufReader::new(std::io::stdin()),
            Box::new(std::io::stdout()),
            true,
        )
    }

    /// The same over any reader and writer: for an extension's own tests. When the reader
    /// ends (or gllinkd says `shutdown`), the commands' channel closes.
    pub fn with_io(
        name: &str,
        version: &str,
        input: impl BufRead + Send + 'static,
        output: Box<dyn Write + Send>,
    ) -> (Arc<Self>, Receiver<Command>) {
        Self::open(name, version, input, output, false)
    }

    fn open(
        name: &str,
        version: &str,
        input: impl BufRead + Send + 'static,
        output: Box<dyn Write + Send>,
        exit_at_end: bool,
    ) -> (Arc<Self>, Receiver<Command>) {
        let rpc = Arc::new(Self {
            name: name.to_owned(),
            version: version.to_owned(),
            out: Mutex::new(output),
            next: AtomicU64::new(1),
            waiting: Mutex::new(HashMap::new()),
            router: Mutex::new(Value::Null),
        });
        let (tx, rx) = mpsc::channel();
        let r = rpc.clone();
        std::thread::spawn(move || {
            r.read(input, &tx);
            if exit_at_end {
                // gllinkd is gone or said `shutdown`: nothing more will be asked of it.
                std::process::exit(0);
            }
        });
        (rpc, rx)
    }

    fn read(&self, input: impl BufRead, commands: &Sender<Command>) {
        for line in input.lines() {
            let Ok(line) = line else { break };
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let id = msg.get("id").cloned();
            match msg.get("method").and_then(Value::as_str) {
                Some("initialize") => {
                    let router = msg["params"]["router"].clone();
                    *self.router.lock().expect("router") = router;
                    self.reply(id, Ok(json!({"name": self.name, "version": self.version})))
                }
                Some("ping") => self.reply(id, Ok(json!({}))),
                Some("shutdown") => break,
                Some(m @ ("entity.set" | "entity.press")) => {
                    let p = msg.get("params").cloned().unwrap_or(Value::Null);
                    let _ = commands.send(Command {
                        id: id.unwrap_or(Value::Null),
                        method: m.to_owned(),
                        entity: p["entity"].as_str().unwrap_or_default().to_owned(),
                        value: p.get("value").cloned().unwrap_or(Value::Null),
                    });
                }
                Some(_) => self.reply(id, Err("Not a method of this extension.".into())),
                None => {
                    // An answer to one of the extension's requests.
                    let Some(rid) = id.and_then(|v| v.as_u64()) else {
                        continue;
                    };
                    if let Some(tx) = self.waiting.lock().expect("waiting").remove(&rid) {
                        let r = match msg.get("error") {
                            Some(e) => Err(e["message"]
                                .as_str()
                                .unwrap_or("gllinkd said no")
                                .to_owned()),
                            None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                        };
                        let _ = tx.send(r);
                    }
                }
            }
        }
        // gllinkd is gone, or asked it to stop: what's waiting gives up, and the commands'
        // channel closes (dropping `commands`'s sender ends the extension's loop).
        self.waiting.lock().expect("waiting").clear();
    }

    fn write(&self, v: &Value) {
        let mut out = self.out.lock().expect("stdout");
        let _ = writeln!(out, "{v}");
        let _ = out.flush();
    }

    fn reply(&self, id: Option<Value>, r: Result<Value, String>) {
        let Some(id) = id else { return };
        self.write(&match r {
            Ok(v) => json!({"jsonrpc": "2.0", "id": id, "result": v}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": e}}),
        });
    }

    /// The router, as gllinkd described it at `initialize`: `{"model", "name", "firmware",
    /// "luci": {"http": 8080, "https": 8443} or null}` (`luci` from gllinkd of Dec 2026).
    /// Null until gllinkd has said, a moment after `start`.
    pub fn router(&self) -> Value {
        self.router.lock().expect("router").clone()
    }

    /// Answers a set or a press: Err's text is what the app shows.
    pub fn answer(&self, id: Value, r: Result<(), String>) {
        self.reply(Some(id), r.map(|()| json!({})));
    }

    /// A notification to gllinkd.
    pub fn notify(&self, method: &str, params: Value) {
        self.write(&json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    /// Asks gllinkd, waiting at most `within`.
    pub fn request(&self, method: &str, params: Value, within: Duration) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        self.waiting.lock().expect("waiting").insert(id, tx);
        self.write(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        let r = rx
            .recv_timeout(within)
            .unwrap_or_else(|_| Err("gllinkd didn't answer".into()));
        self.waiting.lock().expect("waiting").remove(&id);
        r
    }

    /// Its entities: an array of `{id, kind, name, …}` (kinds: switch, choice, reading,
    /// button, text). Declaring one again replaces it, keeping its value.
    pub fn declare(&self, entities: Value) {
        self.notify("entities.declare", entities);
    }

    pub fn remove(&self, ids: &[&str]) {
        self.notify("entities.remove", json!(ids));
    }

    /// New values: `{entity: value, …}`.
    pub fn state(&self, values: Value) {
        self.notify("state", values);
    }

    /// Which entities can be used now: `{entity: bool, …}`.
    pub fn available(&self, which: Value) {
        self.notify("available", which);
    }

    /// Its cards: `[{id, title, symbol?, entities: [ids]}]`.
    pub fn cards(&self, cards: Value) {
        self.notify("cards.declare", cards);
    }

    /// Its status line, as the apps and the screen show it. Plain text is looked up in its
    /// locales as it is.
    pub fn status(&self, text: &str) {
        self.notify("status", json!({"text": text}));
    }

    /// Its status line as text with values ([`t`], host API 2).
    pub fn status_words(&self, words: Value) {
        self.notify("status", json!({"text": words}));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// What it wrote, for the tests to read.
    #[derive(Clone, Default)]
    struct Out(Arc<Mutex<Vec<u8>>>);

    impl Write for Out {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl Out {
        fn lines(&self) -> Vec<Value> {
            String::from_utf8(self.0.lock().unwrap().clone())
                .unwrap()
                .lines()
                .map(|l| serde_json::from_str(l).unwrap())
                .collect()
        }
    }

    #[test]
    fn answers_gllinkd_and_passes_commands_on() {
        let input = concat!(
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"host_api":1,"router":{"model":"GL-E5800","luci":{"http":8080,"https":8443}}}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":3,"method":"entity.set","params":{"entity":"on","value":true}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":4,"method":"entity.press","params":{"entity":"go"}}"#,
            "\n",
            r#"{"jsonrpc":"2.0","id":5,"method":"nope"}"#,
            "\n",
            "not json\n",
        );
        let out = Out::default();
        let (rpc, commands) =
            Rpc::with_io("Test", "1.2.3", Cursor::new(input), Box::new(out.clone()));
        let got: Vec<Command> = commands.iter().collect(); // ends with the input
        assert_eq!(got.len(), 2);
        assert!(got[0].is_set() && got[0].entity == "on" && got[0].value == json!(true));
        assert!(got[1].is_press() && got[1].entity == "go" && got[1].value.is_null());
        assert_eq!(rpc.router()["luci"]["http"], 8080);
        rpc.answer(got[0].id.clone(), Ok(()));
        rpc.answer(got[1].id.clone(), Err("No.".into()));
        let lines = out.lines();
        assert_eq!(
            lines[0]["result"],
            json!({"name": "Test", "version": "1.2.3"})
        );
        assert_eq!(lines[1]["id"], 2);
        assert!(lines[2]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("Not a method"));
        assert_eq!(lines[3], json!({"jsonrpc": "2.0", "id": 3, "result": {}}));
        assert_eq!(lines[4]["error"]["message"], "No.");
    }

    #[test]
    fn requests_get_their_answers() {
        // gllinkd's answer to request 1 arrives after the request is written.
        let (tx, rx) = mpsc::channel::<String>();
        struct Chan(Receiver<String>, Vec<u8>, usize);
        impl std::io::Read for Chan {
            fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                if self.2 >= self.1.len() {
                    match self.0.recv() {
                        Ok(s) => {
                            self.1 = s.into_bytes();
                            self.2 = 0;
                        }
                        Err(_) => return Ok(0),
                    }
                }
                let n = buf.len().min(self.1.len() - self.2);
                buf[..n].copy_from_slice(&self.1[self.2..self.2 + n]);
                self.2 += n;
                Ok(n)
            }
        }
        let out = Out::default();
        let (rpc, _commands) = Rpc::with_io(
            "Test",
            "1",
            std::io::BufReader::new(Chan(rx, Vec::new(), 0)),
            Box::new(out.clone()),
        );
        let r2 = rpc.clone();
        let asker = std::thread::spawn(move || {
            r2.request(
                "router.uci.show",
                json!({"config": "x"}),
                Duration::from_secs(5),
            )
        });
        while out.lines().is_empty() {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(out.lines()[0]["method"], "router.uci.show");
        tx.send("{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{\"a.b\":\"1\"}}\n".into())
            .unwrap();
        assert_eq!(asker.join().unwrap(), Ok(json!({"a.b": "1"})));
        let r3 = rpc.clone();
        let refused =
            std::thread::spawn(move || r3.request("router.run", json!({}), Duration::from_secs(5)));
        while out.lines().len() < 2 {
            std::thread::sleep(Duration::from_millis(5));
        }
        tx.send("{\"jsonrpc\":\"2.0\",\"id\":2,\"error\":{\"code\":-32000,\"message\":\"Not allowed\"}}\n".into())
            .unwrap();
        assert_eq!(refused.join().unwrap(), Err("Not allowed".into()));
        assert_eq!(
            rpc.request("store.get", json!({}), Duration::from_millis(50)),
            Err("gllinkd didn't answer".into())
        );
    }

    #[test]
    fn helpers_say_what_the_protocol_says() {
        let out = Out::default();
        let (rpc, _) = Rpc::with_io("T", "1", Cursor::new(""), Box::new(out.clone()));
        rpc.declare(json!([{"id": "on", "kind": "switch", "name": "On"}]));
        rpc.state(json!({"on": true}));
        rpc.available(json!({"on": true}));
        rpc.cards(json!([{"id": "main", "title": "T", "entities": ["on"]}]));
        rpc.status("Ready");
        rpc.remove(&["on"]);
        let methods: Vec<String> = out
            .lines()
            .iter()
            .map(|l| l["method"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            methods,
            [
                "entities.declare",
                "state",
                "available",
                "cards.declare",
                "status",
                "entities.remove"
            ]
        );
        assert_eq!(out.lines()[4]["params"], json!({"text": "Ready"}));
    }
}
