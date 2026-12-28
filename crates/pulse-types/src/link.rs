//! Linking PCs (stage 6): `link.list`, `link.remove`, `link.way_set`, `alias.list`, `alias.answer`.
//! `spec/door.md` E.3 holds the entries; `spec/linking.md` section 14 holds the rules. `link.start` and `link.accept` are the
//! pairing with a code (section 4.2).

use crate::model::*;

wire_enum! {
    /// What the other PC is to this one.
    pub enum LinkKind {
        SelfLink => "self",
        Child => "child",
        Parent => "parent",
    }
}

wire_enum! {
    pub enum LinkMemberState {
        Active => "active",
        Removed => "removed",
        Left => "left",
    }
}

wire_enum! {
    /// A way that carries messages between linked PCs (spec/linking.md 13).
    pub enum LinkWay {
        Folder => "folder",
        HomeNetwork => "home_network",
        /// The sync server of the account. Only the meeting of `link.start` and `link.accept` names it; `link.list` and `link.way_set` do not.
        Server => "server",
    }
}

wire_enum! {
    /// `ok`: the way works. `off`: the person switched it off. `error`: it is on and cannot run now (`link.list` does not
    /// say why; the log does).
    pub enum LinkWayState {
        Ok => "ok",
        Off => "off",
        Error => "error",
    }
}

params_struct! {
    /// One linked PC as `link.list` shows it.
    pub struct LinkMemberInfo {
        /// 32 lower-case hex digits: the id that `link.remove` and the `pcs` input of the read calls take.
        pub member: String,
        pub label: String,
        pub os: String,
        pub kind: LinkKind,
        pub state: LinkMemberState,
        pub last_seen: Option<Stamp>,
        pub ways: Vec<LinkWay>,
        /// Changes and controls that this PC holds for it and that it has not acked yet.
        pub waiting: u32,
    }
}

params_struct! {
    pub struct LinkWayInfo {
        pub way: LinkWay,
        pub on: bool,
        pub state: LinkWayState,
    }
}

params_struct! {
    pub struct LinkListResult {
        pub members: Vec<LinkMemberInfo>,
        pub ways: Vec<LinkWayInfo>,
        /// This PC's own member id, or null while linking was never switched on.
        pub own_member: Option<String>,
    }
}

req_struct! {
    /// `kind`: what the other PC is to this one. `ways`: the ways to open the meeting on (default: every way that is on).
    pub struct LinkStartParams { kind: LinkKind ; ways: Vec<LinkWay> }
}

params_struct! {
    /// The code to type on the other PC, when it ends, and the ways where the meeting is open.
    pub struct LinkStartResult {
        /// 8 letters and digits as `K7QX-2M9D`.
        pub code: String,
        pub expires_at: Stamp,
        pub ways: Vec<LinkWay>,
    }
}

req_struct! {
    /// `kind`: what the other PC is to this one. `way` and `address` are for a later way (home network, typed address); the folder
    /// way needs neither.
    pub struct LinkAcceptParams { code: String, kind: LinkKind ; way: LinkWay, address: String }
}

req_struct! {
    /// `member` is another member, or this PC's own member id to leave the group.
    pub struct LinkRemoveParams { member: String ; }
}

params_struct! {
    pub struct LinkRemoveResult {
        pub removed: bool,
    }
}

req_struct! {
    pub struct LinkWaySetParams { way: LinkWay, on: bool ; folder: String, port: u16 }
}

wire_enum! {
    pub enum AliasState {
        Proposed => "proposed",
        Confirmed => "confirmed",
        Refused => "refused",
    }
}

params_struct! {
    /// One app key of a group, with the system of the PC that used it.
    pub struct AliasApp {
        pub app: String,
        pub name: String,
        pub os: String,
        /// The label of that PC.
        pub pc: String,
    }
}

params_struct! {
    pub struct AliasGroup {
        /// The smallest app key of the group.
        pub group: String,
        pub state: AliasState,
        pub apps: Vec<AliasApp>,
    }
}

params_struct! {
    /// `groups`: the groups that a person answered (confirmed or refused). `proposals`: the questions that wait.
    pub struct AliasListResult {
        pub groups: Vec<AliasGroup>,
        pub proposals: Vec<AliasGroup>,
    }
}

req_struct! {
    /// `same` true: these apps are one app. False: they are not.
    pub struct AliasAnswerParams { apps: Vec<String>, same: bool ; }
}
