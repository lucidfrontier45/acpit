# コンポーネント設計: Protocol & Codec (`crates/protocol`)

クライアントと Remote Bridge 間の 1 本の `stdio` ストリーム上で、RPC・ACP通信・ターミナル出力・ファイル監視イベントを安全かつ高速に多重化するための仕様。

---

## 1. ハンドシェイク（`stdout` 汚染対策）

SSH や WSL 経由でコマンドを起動した際、リモートの `.bashrc` 等が出力するバナー文字や警告が `stdout` に混入することがある。バイナリフレーム通信を開始する前に、テキスト行のマジックトークンで同期をとる。

1. クライアントが `bridge --workspace <path>` を起動。
2. Bridge は初期化完了後、`stdout` に1行だけ `MYACP_BRIDGE_READY v1\n` を出力して `flush()` する。
3. クライアントは `MYACP_BRIDGE_READY v1\n` を検出するまで `stdout` の行を読み飛ばす（デバッグログには記録する）。
4. マジックトークン検出直後のバイトから、バイナリフレーム通信を開始する。
5. Bridge 自身のログ出力はすべて `stderr` またはログファイルへ逃がし、`stdout` はフレーム専用とする。

---

## 2. フレーミングとシリアライズ

- **フレーミング**: 4バイト長ヘッダ（Big Endian, `u32`）＋ ペイロード
- **シリアライズ**: **MessagePack (`rmp-serde`)**
  - ターミナルの生バイト列や Markdown 内の画像バイナリを Base64 変換なしで高速に運ぶため。
  - `rmp_serde::to_vec_named` を使用し、フィールド名を含めることでバージョン間の後方互換性を確保する。
  - バイト列フィールドには必ず `#[serde(with = "serde_bytes")]` を付与する。
- **最大フレームサイズ**: `32 MiB`（異常なヘッダによる OOM 防止）。

```text
+-----------------------+-----------------------------------+
| Length (4 bytes, BE)  | Payload (MessagePack encoded)     |
+-----------------------+-----------------------------------+
```

---

## 3. メッセージ型定義

### 最上位フレーム (`Frame`)
```rust
#[derive(Debug, Serialize, Deserialize)]
pub enum Frame {
    /// Client -> Bridge: 応答を期待するリクエスト
    Request {
        id: u64,
        req: RpcRequest,
    },
    /// Bridge -> Client: Request に対する応答
    Response {
        id: u64,
        result: Result<RpcResponse, RpcError>,
    },
    /// 双方向: 応答不要なストリーム・通知
    Event(StreamEvent),
}
```

### RPC リクエスト / レスポンス (`RpcRequest` / `RpcResponse`)
| カテゴリ | Request | Response |
|---|---|---|
| **Bridge制御** | `Ping { seq }`, `InitWorkspace { root }` | `Pong { seq }`, `Ok` |
| **File System** | `ListDir { path }`, `ReadTextFile { path }`, `WriteTextFile { path, content }`, `ReadBinaryFile { path }` | `DirEntries(Vec<FileEntry>)`, `TextContent(String)`, `Ok`, `BinaryContent(Vec<u8>)` |
| **Git** | `GitStatus`, `GitDiff { path, staged }`, `GitStage { paths }`, `GitCommit { message }` | `GitStatus(Vec<GitFileStatus>)`, `GitDiff(String)`, `Ok` |
| **Terminal** | `TermOpen { cols, rows, cwd, cmd }`, `TermResize { term_id, cols, rows }`, `TermClose { term_id }` | `TermOpened { term_id }`, `Ok` |
| **ACP** | `AcpSpawn { command, args, env }`, `AcpStop` | `Ok` |

### 双方向イベント (`StreamEvent`)
```rust
#[derive(Debug, Serialize, Deserialize)]
pub enum StreamEvent {
    // Terminal (双方向)
    TermInput { term_id: String, #[serde(with = "serde_bytes")] data: Vec<u8> },
    TermOutput { term_id: String, #[serde(with = "serde_bytes")] data: Vec<u8> },
    TermExit { term_id: String, code: Option<i32> },

    // File Watcher (Bridge -> Client)
    FsChanged { paths: Vec<String> },

    // ACP (双方向: JSON-RPC 2.0 メッセージを透過的に運ぶ)
    AcpMessage { json: String },
    AcpExited { code: Option<i32> },
}
```

---

## 4. 実装上の注意点
- `read_frame` は `UnexpectedEof` を正常な切断（`Ok(None)`）として扱い、上位レイヤーにクリーンな終了を伝える。
- パスはすべて「ワークスペースルートからの相対パス（POSIX形式 `/` 区切り）」または「リモート環境の絶対パス」に統一し、プロトコル上で Windows のバックスラッシュ `\` を混ぜない。