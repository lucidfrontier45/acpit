# コンポーネント設計: UI層統合 (`crates/app` / Markion ベース)

Markion のリッチな Markdown 編集・プレビュー機能を活かしつつ、`WorkspaceClient` トレイト越しにローカル・WSL・SSH のワークスペースを統合する。

---

## 1. `WorkspaceClient` トレイトによる疎結合化

UI 層の全コンポーネント（ファイルツリー、Markdown エディタ、Git パネル、ターミナル、ACP チャット）は、`Arc<dyn WorkspaceClient>` のみに依存する。

```rust
#[async_trait]
pub trait WorkspaceClient: Send + Sync {
    fn subscribe(&self) -> broadcast::Receiver<StreamEvent>;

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
    async fn term_open(&self, cols: u16, rows: u16, cwd: Option<String>, cmd: Option<Vec<String>>) -> Result<String>;
    async fn term_input(&self, term_id: &str, data: Vec<u8>) -> Result<()>;
    async fn term_resize(&self, term_id: &str, cols: u16, rows: u16) -> Result<()>;
    async fn term_close(&self, term_id: &str) -> Result<()>;

    // ACP
    async fn acp_spawn(&self, command: String, args: Vec<String>, env: HashMap<String, String>) -> Result<()>;
    async fn acp_send(&self, json: String) -> Result<()>;
    async fn acp_stop(&self) -> Result<()>;
}
```

---

## 2. 各 UI 機能とリモート対応の勘所

### A. リッチな Markdown Editor / Viewer（Markion ベース）
- **リモート画像の表示**:
  Markdown 内に `![alt](./images/arch.png)` のような相対パス画像がある場合、ローカルのファイルパスとして直接読み込むと SSH/WSL 環境では表示できない。
  - **対策**: プレビューレンダラ（またはカスタムプロトコルハンドラ）で相対パスを解決し、`client.read_binary_file(resolved_path)` でバイト列を取得してメモリキャッシュ（LRU）に保持・描画する。
- **外部変更の反映**:
  `StreamEvent::FsChanged` を購読し、現在開いているファイルが ACP エージェントや外部ツールによって変更された場合、未保存の編集がなければ自動でリロード、未保存編集があれば競合バナーを表示する。

### B. ファイルビューワー & Git 統合
- **遅延読み込み（Lazy Load）**: 大規模リポジトリでも SSH 越しの初回表示を高速にするため、ディレクトリ展開時に `list_dir` を呼ぶ。
- **Git 状態の自動更新**: `FsChanged` イベントをトリガーに（デバウンスして）`git_status` を再取得し、ファイルツリーのバッジや Git パネルを最新化する。

### C. 統合ターミナル UI
- **描画コンポーネント**:
  - WebView 系（Tauri 等）の場合: **`xterm.js`** を使用し、`StreamEvent::TermOutput` を `term.write(data)` へ、`term.onData` を `client.term_input` へ直結する。
  - Rust ネイティブ UI（GPUI / egui / iced 等）の場合: **`alacritty_terminal`** を組み込み、グリッド描画を行う。
- **リサイズ連動**: ペインのサイズ変更イベントをデバウンスして `client.term_resize(term_id, cols, rows)` を呼ぶ。

### D. ACP クライアント UI
- **チャット & ストリーミング**: `StreamEvent::AcpMessage` の JSON-RPC 通知をパースし、エージェントの思考過程・ツール実行状況・Markdown 形式の回答をリアルタイム描画する。
- **ユーザー承認（Permission）ダイアログ**:
  エージェントから `session/request_permission` が届いたら、対象ファイルや実行コマンド・Diff をモーダル（またはインラインカード）で提示し、ユーザーの「許可 / 拒否」の選択結果を JSON-RPC レスポンスとして `client.acp_send` で返す。

---

## 3. 接続先切り替え（ワークスペーススイッチャー）
- 起動時またはコマンドパレットから「ローカルフォルダを開く」「WSL に接続」「SSH ホストに接続」を選択できるようにする。
- 接続先はプロファイル（`~/.config/my-editor/connections.toml` 等）として保存し、接続中はステータスバーに `Local` / `WSL: Ubuntu` / `SSH: dev-server` のように現在の接続先とレイテンシ（`Ping`/`Pong` 結果）を表示する。