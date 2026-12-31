// SPDX-License-Identifier: LicenseRef-MITNC-1.1
// Rights-Reserved: Text and data mining (TDM) reserved — EU 2019/790 Art. 4(3)

//! Protocol limits. All values are inclusive boundaries.

/// Wire protocol version implemented by this crate.
pub const PROTOCOL_VERSION: u32 = 1;

/// Maximum MessagePack payload size of a single frame (32 MiB), excluding the 4 byte header.
pub const MAX_FRAME_SIZE: usize = 32 * 1024 * 1024;

/// Maximum JSON-RPC body length, excluding the line terminator.
pub const MAX_ACP_SIZE: usize = 24 * 1024 * 1024;

/// Maximum UTF-8 byte length of text reads and writes (16 MiB).
pub const MAX_TEXT_SIZE: usize = 16 * 1024 * 1024;

/// Maximum byte length of binary reads (24 MiB).
pub const MAX_BINARY_SIZE: usize = 24 * 1024 * 1024;

/// Maximum UTF-8 byte length of staged or unstaged Git diff output (8 MiB).
pub const MAX_GIT_DIFF_SIZE: usize = 8 * 1024 * 1024;
