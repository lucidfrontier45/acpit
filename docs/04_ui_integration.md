# コンポーネント設計: UI層統合 (`crates/app` / Markion ベース)

Markion のリッチな Markdown 編集・プレビュー機能を活かしつつ、`WorkspaceClient` トレイト越しにローカル・WSL・SSH のワークスペースを統合する。

---

## 1. `WorkspaceClient` トレイトによる疎結合化

UI 層の全コンポーネント（ファイルツリー、Markdown エディタ、Git パネル、ターミナル、ACP チャット）は、`Arc<dyn WorkspaceClient>` のみに依存する。

```rust
#[async_trait]
pub trait WorkspaceClient: Send + Sync {
    async fn ping(&self, seq: u64) -> Result<u64>;
    async fn shutdown(&self) -> Result<()>;
    async fn subscribe_fs(&self) -> Result<broadcast::Receiver<FsChanged>>;

    // File System
    async fn list_dir(&self, path: &str) -> Result<Vec<FileEntry>>;
    async fn read_text_file(&self, path: &str) -> Result<String>;
    async fn write_text_file(&self, path: &str, content: &str) -> Result<()>;
    async fn read_binary_file(&self, path: &str) -> Result<Vec<u8>>;

    // Git
    async fn git_status(&self) -> Result<Vec<GitFileStatus>>;
    async fn git_diff(&self, path: Option<&str>, staged: bool) -> Result<String>;
    async fn git_stage(&self, paths: Vec<String>) -> Result<()>;
    async fn git_commit(&self, message: &str) -> Result<()>;

    // Terminal
    async fn term_open(&self, cols: u16, rows: u16, cwd: Option<String>, cmd: Option<Vec<String>>) -> Result<TerminalSession>;

    // ACP（Phase 1a は Unsupported）
    async fn subscribe_acp(&self) -> Result<mpsc::Receiver<AcpEvent>>;
    async fn acp_spawn(&self, command: String, args: Vec<String>, env: HashMap<String, String>) -> Result<()>;
    async fn acp_send(&self, json: String) -> Result<()>;
    async fn acp_stop(&self) -> Result<()>;
}
```

---

上記は transport の公開 API 案。Result<T> は共通 RpcResult<T>。FsChanged、TerminalEvent、AcpEvent はワイヤーの StreamEvent を用途別に渡す型で、UI は term_id を管理しない。

| TerminalSession の非同期操作 | 契約 |
|---|---|
| input(data: Vec<u8>) | 生バイトを入力 |
| resize(cols: u16, rows: u16) | PTY サイズ変更 |
| recv() → Result<Option<TerminalEvent>> | Output を順に受信し、正常時は Exit の後に None。排出失敗・切断は Err |
| close() | 対象を終了・回収。Drop はベストエフォートの停止要求 |

受信は単一消費者とし、受信待ちの間も入力・リサイズ・停止を行えるようにする。open が返った時点で出力は受信可能。全タブを一つの broadcast から振り分けない。

## 2. 各 UI 機能とリモート対応の勘所

### A. リッチな Markdown Editor / Viewer（Markion ベース）
- **リモート画像の表示**:
  Markdown 内に `![alt](./images/arch.png)` のような相対パス画像がある場合、ローカルのファイルパスとして直接読み込むと SSH/WSL 環境では表示できない。
  - **対策**: プレビューレンダラ（またはカスタムプロトコルハンドラ）で相対パスを解決し、`client.read_binary_file(resolved_path)` でバイト列を取得してメモリキャッシュ（LRU）に保持・描画する。
- **外部変更の反映**:
  `subscribe_fs()` で購読する。空の paths または Lagged は全再読込とし、未保存の編集を上書きしない。現在開いているファイルが ACP エージェントや外部ツールによって変更された場合、未保存の編集がなければ自動でリロード、未保存編集があれば競合バナーを表示する。

### B. ファイルビューワー & Git 統合
- **遅延読み込み（Lazy Load）**: 大規模リポジトリでも SSH 越しの初回表示を高速にするため、ディレクトリ展開時に `list_dir` を呼ぶ。
- **Git 状態の自動更新**: `FsChanged` イベントをトリガーに（デバウンスして）`git_status` を再取得し、ファイルツリーのバッジや Git パネルを最新化する。

workspace がリポジトリの一部でも表示・操作はその範囲に限る。commit 時に Conflict が返ったら、範囲外のステージ済み変更を確認するよう案内する。

### C. 統合ターミナル UI
- タブごとに term_open でセッションを作る。recv の Output を GPUI 側の alacritty_terminal（WebView なら xterm.js）へ渡し、入力とカーソル位置応答を session.input へ返す。ヘッドレス用 responder と二重応答しない。
- サイズ変更をデバウンスして session.resize を呼ぶ。Exit で終了状態を表示する。Timeout 時は出力欠落の可能性を表示する。タブを閉じるときは session.close を呼ぶ。

### D. ACP クライアント UI
- **チャット & ストリーミング**: `subscribe_acp()` の専用受信先で受け取る AcpMessage の JSON-RPC 通知をパースし、エージェントの思考過程・ツール実行状況・Markdown 形式の回答をリアルタイム描画する。
- **ユーザー承認（Permission）ダイアログ**:
  エージェントから `session/request_permission` が届いたら、対象ファイルや実行コマンド・Diff をモーダル（またはインラインカード）で提示し、ユーザーの「許可 / 拒否」の選択結果を JSON-RPC レスポンスとして `client.acp_send` で返す。

---

## 3. 接続先切り替え（ワークスペーススイッチャー）
- 切り替え・終了時は旧クライアントの shutdown を待ち、Watcher と PTY を残さない。
- 起動時またはコマンドパレットから「ローカルフォルダを開く」「WSL に接続」「SSH ホストに接続」を選択できるようにする。
- 接続先はプロファイル（`~/.config/my-editor/connections.toml` 等）として保存し、接続中はステータスバーに `Local` / `WSL: Ubuntu` / `SSH: dev-server` のように現在の接続先とレイテンシ（`Ping`/`Pong` 結果）を表示する。