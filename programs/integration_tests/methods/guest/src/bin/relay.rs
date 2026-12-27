//! Says one fixed thing to one actor: whatever another actor sends it, it answers by sending its
//! stored message to its stored destination. A test can so make the same words come from the actor
//! a program trusts, or from another one in the middle of the same conversation.

use lee_core::{
    account::Actor,
    program::{ReceiveInput, Response, SyncMessage},
};

lee_core::actor_entrypoint!(raw handle_message);

/// A root message, signed by the account, is what to store: `(Actor, Vec<u8>)` in Borsh.
fn handle_message(input: &ReceiveInput) -> Response {
    if input.from.is_none() {
        assert!(input.is_authorized(), "only the account sets its relay");
        return Response::set_state(input.message.clone());
    }
    let (to, message): (Actor, Vec<u8>) =
        borsh::from_slice(&input.pre_state).expect("the relay must be set");
    Response::keep_state().send(SyncMessage {
        to,
        message,
        pda_seeds: Default::default(),
        grants: Default::default(),
    })
}
