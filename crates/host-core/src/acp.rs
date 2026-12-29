// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! ACP agent runner stub. Phase 1a reports every operation as Unsupported.

use acpit_protocol::{RpcError, RpcResult};

pub fn unsupported<T>() -> RpcResult<T> {
    Err(RpcError::unsupported(
        "ACP agent integration is not available in Phase 1a",
    ))
}
