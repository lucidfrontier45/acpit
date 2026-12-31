# ACPクライアント兼リッチエディタ 実装プラン（全体概要）

## 1. プロジェクトの目的と要件
Rune をベースとしたクロスプラットフォームなUI層と、Rust製の軽量な実行エンジン（`host-core` / Remote Bridge）を組み合わせ、ローカル・WSL・SSHのいずれの環境でもシームレスに動作する開発環境を構築する。

### 実現する機能
- **ACPクライアント**: Agent Client Protocol (JSON-RPC 2.0 over stdio) 対応、ユーザー承認（Permission）UI、チャットストリーム表示
- **ファイルビューワー**: `.gitignore` を考慮した高速なディレクトリ走査とファイル監視
- **リッチなMarkdown Editor / Viewer**: Rune による編集・プレビュー体験（リモート環境上の相対パス画像表示にも対応）
- **Terminal 統合**: 複数タブ・対話シェル・リサイズ対応の統合ターミナル（ACPエージェントのコマンド実行とも連携）
- **Git 統合**: ステータス確認、Diff表示、ステージング、コミット等の基本操作
- **ローカル / SSH / WSL 対応**: 接続先を意識させない統一的な操作感
- **クロスプラットフォーム**: Windows / macOS / Linux 対応

---

## 2. 全体アーキテクチャ（Zed型 Split Architecture）

UI層は接続先（ローカル / WSL / SSH）を一切意識せず、すべて **`WorkspaceClient` トレイト** 経由で操作する。
リモート接続時は、Zed の `remote_server` の設計思想（単一バイナリの自動配置＋1本の `stdio` 多重化）を採用しつつ、ACPとエディタ機能に特化した極薄の独自 **Remote Bridge** を配置する。

```text
┌──────────────────────────────────────────────────────────┐
│  UI層 (Rune ベース / クロスプラットフォーム)              │
│  [Markdown Editor/Viewer] [File Tree] [Git UI]           │
│  [ACP Chat & 承認UI]      [Terminal UI]                  │
└───────────────────────────┬──────────────────────────────┘
                            │ WorkspaceClient (統一API)
             ┌──────────────┴──────────────┐
             ▼ (ローカル実行)               ▼ (SSH / WSL)
   [LocalWorkspaceClient]          [RemoteWorkspaceClient]
   (host-core を直接呼び出し)        (Transport: ssh -T / wsl.exe)
                                           │ 1本の stdio (Length-Prefixed + MessagePack)
                                           ▼
                                  [Remote Bridge (単一バイナリ)]
                                           │
                                  [host-core (リモート側で実行)]
                                    ├── ACP Agent Runner
                                    ├── File System & Watcher
                                    ├── Git Engine
                                    └── PTY Manager (Terminal)
```

### この構成のメリット
1. **ローカル実行のオーバーヘッドゼロ**: ローカル時は `host-core` をインプロセスで直接呼び出す。
2. **コード重複ゼロ**: `bridge` バイナリは `host-core` を `stdio` のRPCに繋ぐだけの薄いラッパーであり、機能追加がローカル・WSL・SSHすべてに自動反映される。
3. **ライセンスの分離**: Zed エディタ本体ではなく、MIT の Rune / rune-kit を利用する。Markion 由来の実装（MIT）と Lucide アイコンのライセンスは `crates/app/assets` に保持する。
4. **低遅延・高信頼**: ファイルI/O・ファイル監視・Git操作・PTY・ACPエージェントのローカル処理をすべてリモート側で完結させ、UIに必要な差分と承認リクエストのみを通信する。

---

## 3. Cargo Workspace 構成

```text
acpit/
├── Cargo.toml                  # Workspace 定義
└── crates/
    ├── acpit/                  # Phase 1a ヘッドレス CLI
    ├── protocol/               # Frame, RpcRequest/Response, StreamEvent, Codec (MessagePack)
    ├── host-core/              # コア実行エンジン (ACP, FS, Watcher, Git, PTY)
    ├── bridge/                 # リモート配置用の単一バイナリ (musl静的リンク対象)
    ├── transport/              # WorkspaceClient / TerminalSession / Local・Remote 実装・接続管理
    └── app/                    # Rune ベースの UI 本体
```

---

## 4. 開発ロードマップ

### Phase 1a: ローカル基盤とヘッドレス CLI
- 仮想 Cargo workspace を構成する。依存方向は CLI・将来の UI → transport → host-core → protocol。transport も protocol の共通型を使い、将来の bridge は host-core と protocol を利用する。
- protocol に v1 の型・エラー・上限・コーデック、host-core に FS・Watcher・Git・PTY、transport にクライアント API とローカル実装を置く。ACP は型と Unsupported スタブのみ。
- CLI で一覧・読み書き・監視・Git・ターミナル・ping を動かし、テストと実機スモークで終了処理まで確認する。UI やリモート接続は完了条件に含めない。

### Phase 1b–1c: ローカル UI 統合と Rune 移行
- `acpit-app` は Rune のテキスト入力と Markion v0.8.3 由来のテーマ・プレビュー処理を使うローカルデスクトップ UI。Windows GNU で検証。ビルドと操作は [UI 層統合](./04_ui_integration.md) を参照。
- CLI と UI は同じ `LocalWorkspaceClient` 経由で FS・Git・PTY を利用する。WSL、SSH、ACP エージェントは後続フェーズ。

### Phase 2: ACPクライアント統合
- ローカルの CLI（`acpit --workspace . acp`）と Rune UI（ACP → Start pi-bolt）は transport の共通セッションを使用。既定は `pi-bolt --acp`、単一セッション、履歴はメモリ内のみ。操作と権限の制約は [UI 層統合](./04_ui_integration.md) を参照。
- `host-core` に ACP エージェントのプロセス管理と JSON-RPC 中継を実装
- エージェントからの `fs/*` や `terminal/*` リクエストを `host-core` 内で処理・ルーティング
- UI に ACP チャットペインとユーザー承認ダイアログ（`session/request_permission`）を実装

### Phase 3: Remote Bridge 化と WSL 対応
- `bridge` バイナリを作成し、`stdio` のハンドシェイクと MessagePack フレーム通信を実装
- `RemoteWorkspaceClient`（優先度付き送受信キュー + `oneshot` RPC管理）を実装
- まずは手元でデバッグしやすい WSL（`wsl.exe`）経由での自動配置・起動・疎通を完成させる

### Phase 4: SSH 対応と運用面の仕上げ
- `Transport` に `ssh -T` による接続・バイナリ自動転送・ログインシェル経由の起動を追加
- ネットワーク切断時の検知・再接続フロー、リモート側のゾンビプロセス防止（親プロセス終了時の確実なKill）を実装
- リモート上の Markdown 相対パス画像キャッシュ等のパフォーマンスチューニング

### 進捗チェックリスト
各フェーズの完了はマージされた PR に対応する。このチェックリストを全体の進捗の正式な記録とし、作業を完了したら更新する。各フェーズの計画は `.plan/` を参照する。

- Phase 1a: ローカル基盤とヘッドレス CLI
  - [x] 仮想 Cargo workspace、`protocol`、`host-core`、`transport`、`acpit` CLI（PR #1）
- Phase 1b–1c: ローカル UI 統合と Rune 移行
  - [x] Markion 由来のローカル UI（PR #2）
  - [x] GPUI から Rune への移行（PR #3）
  - [ ] 物理高 DPI ディスプレイでの実機確認。検証環境が 1920x1080 / 96 DPI の単一ディスプレイのため未実施。2 倍スケールの headless 描画（`dark` シナリオ、2000x1400）と `Runtime`（`Env.scale = 2`）は確認済み
  - [ ] Linux と macOS でのネイティブ起動の実機確認。`x86_64-unknown-linux-musl` と `aarch64-apple-darwin` はクロス `cargo check` のみ成功
- Phase 2: ACPクライアント統合
  - [x] `host-core` の ACP エージェントのプロセス管理と JSON-RPC 中継（PR #4）
  - [x] エージェントからの `fs/*`、`terminal/*` リクエストのルーティング、権限要求と未保存バッファの競合処理
  - [x] ACP チャットペインとユーザー承認カード、CLI の REPL と単発プロンプト（PR #4）
  - [ ] 承認拒否の pi-bolt 実機確認。pi-bolt 1.12.0 の default では承認要求が発生しないため、モックと Rune の headless 検証のみ
- Phase 3: Remote Bridge 化と WSL 対応
  - [ ] `bridge` バイナリと stdio ハンドシェイク、MessagePack フレーム通信
  - [ ] `RemoteWorkspaceClient`
  - [ ] WSL（`wsl.exe`）経由での自動配置・起動・疎通
- Phase 4: SSH 対応と運用面の仕上げ
  - [ ] `ssh -T` による接続、バイナリ自動転送、ログインシェル経由の起動
  - [ ] 切断検知・再接続、リモート側のゾンビプロセス防止
  - [ ] リモート上の Markdown 相対パス画像キャッシュ等のパフォーマンスチューニング

---

## 5. 各コンポーネント詳細ドキュメント
- [01_protocol.md](./01_protocol.md): 通信プロトコル・フレーミング・型定義
- [02_host_core.md](./02_host_core.md): コア実行エンジン（ACP, FS, Git, PTY）
- [03_bridge_and_transport.md](./03_bridge_and_transport.md): Remote Bridge・自動デプロイ・Transport層
- [04_ui_integration.md](./04_ui_integration.md): UI層統合（Rune, `WorkspaceClient`, Terminal UI）
