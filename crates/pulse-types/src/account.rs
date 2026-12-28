//! The account of the paid sync (stage 7): `account.status`, `account.sign_in`, `account.sign_out`.
//! `spec/door.md` E.7 holds the entries; `spec/sync-server.md` holds the rules. The service keeps the token and never
//! shows it; no call here ever carries a password, a token or the email link.

use crate::model::*;

wire_enum! {
    /// Whether this person has signed in on this PC.
    pub enum AccountState {
        SignedOut => "signed_out",
        /// A sign-in runs: the person has the code and the page and has not finished.
        SigningIn => "signing_in",
        SignedIn => "signed_in",
    }
}

wire_enum! {
    /// How the sync through the server is doing. `off` when nobody is signed in.
    pub enum AccountSync {
        Off => "off",
        Ok => "ok",
        Connecting => "connecting",
        Down => "down",
        /// The account has no plan that passes (spec/sync-server.md 4). Self-linking goes on.
        PlanRequired => "plan_required",
        /// The app is too old for the server's API.
        VersionTooOld => "version_too_old",
    }
}

wire_enum! {
    /// Why a sign-in or a sign-in that was running ended with no account (shown once).
    pub enum AccountEnded {
        /// The person refused on the page.
        Refused => "refused",
        /// The 10 minutes passed.
        Expired => "expired",
        /// The server could not be reached when the sign-in started.
        Unreachable => "unreachable",
        /// The PC was removed from the account on the website or another PC.
        Removed => "removed",
        /// The server no longer knows the token of this PC.
        SignedOutByServer => "signed_out_by_server",
        /// Another PC used this PC's token (a copied data file).
        Clone => "clone",
    }
}

params_struct! {
    /// The sign-in that runs: the 8 letters (as `ABCD-EFGH`), the page to open in the browser, and when the code dies.
    pub struct AccountSignIn {
        pub user_code: String,
        /// An `https://` address on the account host of the build (a room build: the address of the test server).
        pub page: String,
        pub expires: Stamp,
    }
}

params_struct! {
    /// The plan as the server last showed it (`none`, `trial`, `active`, `past_due`, `ended`), and its end if it has one.
    pub struct AccountPlan {
        pub state: String,
        pub until: Option<Stamp>,
    }
}

params_struct! {
    /// The answer of the three account calls. `account.status` never calls the server: it shows what the service holds.
    pub struct AccountStatusResult {
        /// This build has the address of a server. False in a build without one: the paid sync is not available.
        pub available: bool,
        pub state: AccountState,
        pub sync: AccountSync,
        /// While `state` is `signing_in`, once the server gave the code.
        pub sign_in: Option<AccountSignIn>,
        /// When `state` is `signed_in`: the plan, as of the last time the service asked the server.
        pub plan: Option<AccountPlan>,
        /// The other PCs of the account, as of the last time the service asked the server.
        pub pcs: Option<u32>,
        /// Why the last sign-in or account ended, until a new sign-in starts.
        pub ended: Option<AccountEnded>,
    }
}

req_struct! {
    /// `account.sign_in`: the label of this PC on the server. The default is the label that linking shows ("PC 1").
    pub struct AccountSignInParams { ; label: String }
}
