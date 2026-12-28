//! Small macros shared by the type modules.

/// A string enum on the wire. It gets `ALL` (every value, in order) and `wire_name`.
///
/// Every word list also gets the value `Unknown` (door section B, rules 4 and 5). A word that this build does not
/// know reads as `Unknown`, so a tray of release N can read a message of release N+1. `ALL` does not hold `Unknown`.
macro_rules! wire_enum {
    ($(#[$m:meta])* $vis:vis enum $name:ident { $($(#[$vm:meta])* $var:ident => $s:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, ::serde::Serialize, ::serde::Deserialize)]
        $vis enum $name {
            $( $(#[$vm])* #[serde(rename = $s)] $var, )+
            /// A word that this build does not know. A person never sees it; a face shows nothing for it.
            #[serde(other, rename = "unknown")]
            Unknown,
        }
        impl $name {
            /// Every value, in the order of the document.
            pub const ALL: &'static [$name] = &[$($name::$var),+];
            /// The name as it appears on the wire.
            pub fn wire_name(self) -> &'static str {
                match self { $($name::$var => $s,)+ $name::Unknown => "unknown" }
            }
        }
    };
}

/// A struct for a result, an event or a command: every field is always written (an empty `Option` is `null`).
/// Also used for a struct with no fields (`{}` on the wire).
///
/// Unknown fields: with the feature `strict` (the tests) they are refused. In every other build they are
/// ignored, so a face of release N reads a message of release N+1 (door section B, rule 4).
macro_rules! params_struct {
    ($(#[$m:meta])* pub struct $name:ident { $($(#[$fm:meta])* pub $field:ident : $ty:ty),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
        #[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
        pub struct $name { $($(#[$fm])* pub $field : $ty),* }
    };
}

/// A request parameter struct. Fields before `;` are required. Fields after `;` are optional:
/// they may be left out, and they are left out again when written.
macro_rules! req_struct {
    ($(#[$m:meta])* pub struct $name:ident { $($rf:ident : $rt:ty),* ; $($of:ident : $ot:ty),* $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, PartialEq, ::serde::Serialize, ::serde::Deserialize)]
        #[cfg_attr(feature = "strict", serde(deny_unknown_fields))]
        pub struct $name {
            $(pub $rf : $rt,)*
            $(
                #[serde(default, skip_serializing_if = "Option::is_none")]
                pub $of : Option<$ot>,
            )*
        }
    };
}
