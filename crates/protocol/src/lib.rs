// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Wire protocol v1: frames, RPC types, stream events, limits and codec.

pub mod codec;
pub mod event;
pub mod frame;
pub mod limits;
pub mod rpc;

pub use codec::{encode_frame, read_frame, write_frame};
pub use event::{FileEntry, GitFileStatus, StreamEvent};
pub use frame::Frame;
pub use limits::{
    MAX_BINARY_SIZE, MAX_FRAME_SIZE, MAX_GIT_DIFF_SIZE, MAX_TEXT_SIZE, PROTOCOL_VERSION,
};
pub use rpc::{ErrorCode, RpcError, RpcRequest, RpcResponse, RpcResult};

#[cfg(test)]
mod tests;
