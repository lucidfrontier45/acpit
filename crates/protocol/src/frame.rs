// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Top-level wire frame.

use serde::{Deserialize, Serialize};

use crate::event::StreamEvent;
use crate::rpc::{RpcError, RpcRequest, RpcResponse};

/// Top-level frame exchanged over the multiplexed stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Frame {
    /// Client -> Bridge: request expecting a response with the same id.
    Request { id: u64, req: RpcRequest },
    /// Bridge -> Client: response to a request with the same id.
    Response {
        id: u64,
        result: Result<RpcResponse, RpcError>,
    },
    /// Bidirectional: stream events and notifications that need no response.
    Event(StreamEvent),
}
