//! The smallest router extension: one switch. Build it for the router with
//! `cargo zigbuild --release --target aarch64-unknown-linux-musl --example hello`.
use gllink_router_ext::{json, Rpc};

fn main() {
    let (rpc, commands) = Rpc::start("Hello", env!("CARGO_PKG_VERSION"));
    rpc.declare(json!([{"id": "on", "kind": "switch", "name": "Hello", "symbol": "hand.wave"}]));
    rpc.cards(json!([{"id": "main", "title": "Hello", "entities": ["on"]}]));
    rpc.state(json!({"on": false}));
    rpc.status("Off");
    for cmd in commands {
        if cmd.is_set() && cmd.entity == "on" {
            let on = cmd.value.as_bool().unwrap_or(false);
            rpc.state(json!({"on": on}));
            rpc.status(if on { "On" } else { "Off" });
            rpc.answer(cmd.id, Ok(()));
        } else {
            rpc.answer(cmd.id, Err("Not one of its controls.".into()));
        }
    }
}
