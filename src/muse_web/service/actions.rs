//! Explicit room-scoped equivalents of agent operations. No dynamic operation
//! names or caller-supplied rooms reach the shared dispatcher.
use super::*;

pub(super) struct Paired<'a> {
    pub agent: &'a str,
    pub room: &'a str,
    pub chat_hash: &'a str,
    pub after: i64,
    pub actions: bool,
}

pub(super) fn is_room_op(op: &str) -> bool {
    matches!(
        op,
        "read" | "wait" | "participants" | "reactions" | "attachment" | "send" | "react" | "delete"
    )
}

impl Call<'_> {
    pub(super) fn muse_room_action(
        &self,
        paired: Paired<'_>,
        op: &str,
        a: &V,
        state: &V,
    ) -> Result<Reply> {
        self.scoped_room_action(
            crate::room_scope::RoomScope {
                agent: paired.agent,
                room: paired.room,
                namespace: crate::room_scope::ReplayNamespace::Muse(paired.chat_hash),
                after: paired.after,
                actions: paired.actions,
            },
            op,
            a,
            state,
        )
    }
}
