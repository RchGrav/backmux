//! Phase 3 selectable `backmux todo` master, quorum/witness epoch fencing,
//! offline `CheckoutLease` + `todo_outbox`, and SHA-256 event hash chain (`BM-51`).
pub(super) mod certs;
pub(super) mod leases;
pub(super) mod master_ops;
pub(super) mod master_rpc;
pub(super) mod outbox;
pub(super) mod schema;
pub(in crate::api::tasks::issues::todo) mod transport;

#[cfg(test)]
mod tests;

pub(in crate::api::tasks::issues::todo) use schema::{ensure_schema, refresh_hash_chain};
pub(in crate::api::tasks::issues::todo) use leases::{
    checkout_dispatch, route_todo_mutation, unlock_dispatch,
};
pub(in crate::api::tasks::issues::todo) use master_ops::master_dispatch;
pub(in crate::api::tasks::issues::todo) use master_rpc::cluster_rpc_dispatch;
pub(in crate::api::tasks::issues::todo) use outbox::reconcile_outbox_with_master;
