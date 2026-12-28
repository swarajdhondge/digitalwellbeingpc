//! The test pairing of linking: two PCs swap their public cards by hand (spec/linking.md 3.2, 4.2 step 4).
//!
//! This is NOT the pairing of the product. The pairing with a short code is `link.start` and `link.accept` (`brain/pairing.rs`).
//! A card holds public keys only, so passing it by hand is safe for a test, but it proves nothing about who holds the other PC.
//! It stays for the tests that need what the real pairing does not build yet: a child's or a parent's PC (`tests/remote.rs`) and
//! the data sync tests (`tests/linking.rs`). The two-machine check (the test script) links with a code.

use crate::brain::remote::{LinkAnswer, LinkReq, Member, MemberKind};
use crate::errors::DoorError;
use crate::Running;
use serde_json::Value;

/// Switch linking on for the person of the service (once) and give this PC's public card.
pub fn card_of(svc: &Running, label: &str) -> Result<Value, DoorError> {
    match svc.link(LinkReq::MyCard { label: label.to_string() })? {
        LinkAnswer::Card(c) => Ok(c),
        _ => Err(DoorError::internal()),
    }
}

/// Make the PC of `card` a member of this PC. `kind` is what that PC is to this one.
pub fn add_card(svc: &Running, card: &Value, kind: MemberKind) -> Result<(), DoorError> {
    svc.link(LinkReq::AddMember(Member { card: card.clone(), kind, introduced_by: None })).map(|_| ())
}

/// The id of the member that a card names (32 hex digits).
pub fn member_id(card: &Value) -> Option<String> {
    card.get("member").and_then(Value::as_str).map(str::to_string)
}

/// Link two services in one process as PCs of one person. Returns the member ids of `a` and of `b`.
pub fn pair(a: &Running, a_label: &str, b: &Running, b_label: &str) -> Result<(String, String), DoorError> {
    let (ca, cb) = (card_of(a, a_label)?, card_of(b, b_label)?);
    add_card(a, &cb, MemberKind::SelfLink)?;
    add_card(b, &ca, MemberKind::SelfLink)?;
    Ok((member_id(&ca).ok_or_else(DoorError::internal)?, member_id(&cb).ok_or_else(DoorError::internal)?))
}
