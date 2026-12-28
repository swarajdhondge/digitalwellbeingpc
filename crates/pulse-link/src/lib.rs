//! The sync core of linking (`spec/linking.md`): pure logic over `pulse-store`, with no network code.
//!
//! - `schema`: the link tables and the outbox triggers, made by `enable` the first time a person links (section 2).
//! - `crypto`: the locked envelope, suite 1 (section 5): HPKE to lock, Ed25519 to sign.
//! - `member`: this member's keys and the other members (sections 3, 4.2 step 4).
//! - `bundle`: build a state message from the outbox, and answer a resync (sections 6, 7).
//! - `apply`: apply a message in one transaction (sections 8, 9).
//! - `node`: `send_bundle`, `receive`, acks, the 30 day rule (sections 6.3, 8.5, 8.6).
//!
//! - `control`: the `control` message and the state it needs (section 6.7).
//! - `ops`: the member list, the ways that are on, "this PC" and "my PCs", and the alias groups.
//!
//! - `pair`: the pairing with a code, HPKE in PSK mode (section 4.2; the steps and the locks only, the service moves the blobs).
//!
//! Not built here: the ways that carry bytes, split messages, `live`, introductions, the link events `introduce`, `keys`, `label` and `ways`, dashboards.

mod account;
mod apply;
mod bundle;
mod clock;
mod control;
mod crypto;
mod error;
mod events;
mod member;
mod node;
mod ops;
mod pair;
mod schema;
mod util;

#[cfg(test)]
mod tests;

pub use account::{Account, clear as account_clear, load as account_load, save as account_save, update_state as account_update_state};
pub use apply::ApplyReport;
pub use clock::{next_changed_ms, remove_limit, set_category, set_limit, set_setting};
pub use crypto::{ENVELOPE_MAX, SUITE_1};
pub use error::{LinkError, Result};
pub use control::{
    NOTE_EARLY_STOP, NOTE_STARTED, ack_control, clear_control_note, control_note, control_seen, forget_control, mark_control_seen, rule_stamp,
    seal_control, seal_note, send_control, set_control_note, set_rule_stamp, waiting_controls, waiting_count,
};
pub use member::{Card, Kind, MemberState, add_member, add_member_from, confirm_member, enable, is_enabled, members, my_card, remove_member};
pub use ops::{
    ALIAS_CONFIRMED, ALIAS_PROPOSED, ALIAS_REFUSED, AliasApp, AliasGroup, MemberInfo, WAY_FOLDER, WAY_HOME, WayRow, active_member_ids, alias_groups,
    answer_alias, member_from_hex, member_hex, member_infos, my_member_id, outbox_top, own_devs, propose_aliases, self_pcs, set_way, this_pc_label,
    user_uuid, ways,
};
pub use events::{announce_removed, announce_server_map, leave_group, server_device_of};
pub use node::{Received, expire_away, receive, receive_family, request_resync, send_pending};
pub use pair::{
    ALPHABET, CODE_LETTERS, CODE_LIFETIME_MS, KIND_FIRST, KIND_OFFER, KIND_REFUSED, KIND_SECOND, blob_kind, clean_code, my_kem_secret, new_code, new_meeting_keys,
    offer_blob, open_first, open_second, parse_offer, refusal_blob, seal_first, seal_second, show_code,
};
pub use schema::AWAY_DAYS;
