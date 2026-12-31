# Rune UI 層統合 (`crates/app`)

ローカルフォルダで Rune と ACP v1 を利用できる。WSL / SSH は後続フェーズ。

## Windows GNU でのビルド・検証

Git、Rust 1.100 以降（`x86_64-pc-windows-gnu`）、MinGW-w64（`as`、`dlltool`）を用意する。初回は GitHub と crates.io への接続が必要。描画には DX12 を使用する。

```powershell
cargo build --locked -p acpit-app
cargo run --locked -p acpit-app -- 'D:\workspace\example'
cargo test --locked -p acpit-app
powershell -NoProfile -ExecutionPolicy Bypass -File crates/app/scripts/headless.ps1
```

最後のスクリプトは一時 Git リポジトリを作り、Rune の `--realtime --script --tree --snap` で 11 画面（ACP ペインはエージェントを起動せず確認）を確認する。`target/acpit/headless/` に操作 JSON・PNG・要素ツリーを出力し、対象のキー・ロール・寸法や編集結果を検査する。端末シナリオは既定シェルを実際に起動する。スクリプトのフォルダ選択はダイアログ応答を模擬する。実機では IME の未確定表示・確定・取消、OS クリップボード、フォルダ選択、高 DPI、アイドル負荷も確認する。

## Rune の更新と配布

ルートの `[workspace.dependencies]` で `rune` と `rune-kit` の Git URL と 40 桁の `rev` を必ず揃える。現在は `2a85f95ec735d3b15c09b5d5226244d701a1394f`。変更後は `cargo check` で `Cargo.lock` を更新し、`cargo tree -p acpit-app`、ワークスペース検証、上記の画面検証、実機確認を行う。API は固定したリビジョンの Rust ソースとサンプルで確認する。配布物には `crates/app/assets/` の `LICENSE.rune`（MIT）、`LICENSE.markion`、`LICENSE.lucide` を含め、alacritty_terminal（Apache-2.0）など推移依存のライセンス・通知要件も確認する。

## ランタイム

`AppSpec` の初回描画後に `on_ready` から接続を開始する。`AppState` は `Idle → Opening → Connected → ShuttingDown` を管理する。Tokio の完了通知は `Bridge` と Rune の `Waker` を通じて `poll` が回収し、切り替え前の世代を破棄する。ファイル操作・Git・端末は `WorkspaceClient` 経由に限定する。保存や Git 操作中は終了・切り替えを拒否し、未保存時は確認する。終了時は `QuitResponse::Defer` で切断完了を待つ。

`SplitView` と仮想化 `Sidebar`、タブ別 `TextEdit`、Git の `DiffView`、端末の `GridRow` を使う。Markdown は `pulldown-cmark` と `syntect` でバックグラウンド解析し、文書ごとの要求番号で古い結果を破棄する。

## Phase 1c の操作（Windows）

| 操作 | キーまたは手順 |
|---|---|
| フォルダ選択・切り替え | Ctrl+Shift+O または Open folder… |
| サイドバー | Ctrl+Shift+B。Explorer でディレクトリを展開し、ファイルを開く |
| 編集 | Ctrl+S 保存、Ctrl+Z Undo、Ctrl+Y / Ctrl+Shift+Z Redo |
| タブ | Ctrl+Tab で次へ、Ctrl+W で閉じる、Ctrl+1 でエディタへ |
| Git | Git のファイル名で差分、Stage / Unstage で index 操作。メッセージを入力して Commit staged |
| 端末 | Ctrl+J 表示切り替え、Ctrl+Shift+J または + で追加、Ctrl+V 貼り付け、× で終了 |
| 設定 | Ctrl+, または歯車。System / Paper / Ink、エディタフォント、左右・下部パネルのサイズをセッション内で変更 |

テキストファイルは UTF-8。拡張子 md / markdown はソースとプレビューの分割表示。
未保存のタブには • が付く。閉じる・切り替える・終了するときは、Cancel で編集に戻り
Ctrl+S で保存するか、Discard で破棄する。競合中の保存には明示的な上書き確認が必要。
保存前に元の内容を再確認するが、外部プロセスと原子的な比較・書き込みは行わない。
ツリーには作成・移動・削除操作はない。Git 操作には PATH 上の Git が必要。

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
    async fn git_unstage(&self, paths: Vec<String>) -> Result<()>;
    async fn git_commit(&self, message: &str) -> Result<()>;

    // Terminal
    async fn term_open(&self, cols: u16, rows: u16, cwd: Option<String>, cmd: Option<Vec<String>>) -> Result<TerminalSession>;

    // ACP v1（ローカル）
    fn acp_cwd(&self) -> std::path::PathBuf;
    async fn subscribe_acp(&self) -> Result<mpsc::Receiver<AcpEvent>>;
    async fn acp_spawn(&self, command: String, args: Vec<String>, env: HashMap<String, String>) -> Result<()>;
    async fn acp_send(&self, json: String) -> Result<()>;
    async fn acp_stop(&self) -> Result<()>;
}
```

---

上記は transport の公開 API。Result<T> は共通 RpcResult<T>。FsChanged、TerminalEvent、AcpEvent はワイヤーの StreamEvent を用途別に渡す型で、UI は term_id を管理しない。

| TerminalSession の非同期操作 | 契約 |
|---|---|
| input(data: Vec<u8>) | 生バイトを入力 |
| resize(cols: u16, rows: u16) | PTY サイズ変更 |
| recv() → Result<Option<TerminalEvent>> | Output を順に受信し、正常時は Exit の後に None。排出失敗・切断は Err |
| close() | 対象を終了・回収。Drop はベストエフォートの停止要求 |

受信は単一消費者とし、受信待ちの間も入力・リサイズ・停止を行えるようにする。open が返った時点で出力は受信可能。全タブを一つの broadcast から振り分けない。

## 2. 各 UI 機能とリモート対応の勘所

### A. リッチな Markdown Editor / Viewer（Rune）
- **リモート画像の表示**:
  Markdown 内に `![alt](./images/arch.png)` のような相対パス画像がある場合、ローカルのファイルパスとして直接読み込むと SSH/WSL 環境では表示できない。
  - **対策**: 文書から相対パスを解決し、`client.read_binary_file(resolved_path)` で取得する。PNG・JPEG・WebP・GIF は解決後のパスをキーに、文書ごとに合計 64 MiB（デコード前）までキャッシュする。クエリやフラグメントだけが異なる参照は共有し、参照が消えた画像や変更された画像は破棄する。上限超過、絶対パス、範囲外、未対応形式や読み込み失敗は代替表示にする。
- **外部変更の反映**:
  `subscribe_fs()` で購読する。空の paths または Lagged は全再読込とし、未保存の編集を上書きしない。現在開いているファイルが ACP エージェントや外部ツールによって変更された場合、未保存の編集がなければ自動でリロード、未保存編集があれば競合バナーを表示する。

### B. ファイルビューワー & Git 統合
- **遅延読み込み（Lazy Load）**: 大規模リポジトリでも SSH 越しの初回表示を高速にするため、ディレクトリ展開時に `list_dir` を呼ぶ。
- **Git 状態の自動更新**: `FsChanged` イベントをトリガーに（デバウンスして）`git_status` を再取得し、Git パネルを最新化する。

workspace がリポジトリの一部でも表示・操作はその範囲に限る。commit 時に Conflict が返ったら、範囲外のステージ済み変更を確認するよう案内する。

### C. 統合ターミナル UI
- タブごとに term_open でセッションを作る。recv の Output を alacritty_terminalへ渡し、入力とカーソル位置応答を session.input へ返す。ヘッドレス用 responder と二重応答しない。
- 列数・行数が変化した場合だけ session.resize を呼ぶ。Exit で終了状態を表示する。Timeout 時は出力欠落の可能性を表示する。タブを閉じるときは session.close を呼ぶ。

### D. ACP クライアント UI（Phase 2）

- 認証済みの pi-bolt を PATH に用意し、信頼するフォルダで ACP → Start pi-bolt を選ぶ。右ペインは境界ドラッグで幅変更、× は非表示のみ。Stop はプロセスを終了し、New は起動し直して履歴をリセットする。
- 複数行入力は Send で送信。Cancel generation で生成停止（接続維持）。Latest ↓ で末尾追従を再開。Markdown のコードは Copy code でコピー。思考やツールのカードを押して詳細を開く。
- pi-bolt の default モードは直接ファイル変更・コマンド実行が可能。明示的な承認要求だけがカードになる。未選択での Cancel は選択肢による拒否とは区別する。ACP terminal の出力は読み取り専用タブ（閉じたタブは同じ端末の追加出力で再表示しない）、エージェント自身が実行した操作は提供されたツール通知で確認する。
- ファイル監視・Git 更新は通常の外部変更と共通。未保存編集との競合は上書きしない。ワークスペース切り替えで chat をリセットし、古い世代の通知は破棄する。
- **チャット & ストリーミング**: `subscribe_acp()` の専用受信先で受け取る AcpMessage の JSON-RPC 通知をパースし、エージェントの思考過程・ツール実行状況・Markdown 形式の回答をリアルタイム描画する。
- **ユーザー承認（Permission）ダイアログ**:
  エージェントから `session/request_permission` が届いたら、対象ファイルや実行コマンド・Diff をモーダル（またはインラインカード）で提示し、ユーザーの「許可 / 拒否」の選択結果を JSON-RPC レスポンスとして `client.acp_send` で返す。

---

## 3. 接続先切り替え（ワークスペーススイッチャー）
- 切り替え・終了時は旧クライアントの shutdown を待ち、Watcher と PTY を残さない。
- Phase 1c ではローカルフォルダのみ。以下は Phase 3 以降の構想。
- 起動時またはコマンドパレットから「ローカルフォルダを開く」「WSL に接続」「SSH ホストに接続」を選択できるようにする。
- 接続先はプロファイル（`~/.config/my-editor/connections.toml` 等）として保存し、接続中はステータスバーに `Local` / `WSL: Ubuntu` / `SSH: dev-server` のように現在の接続先とレイテンシ（`Ping`/`Pong` 結果）を表示する。
