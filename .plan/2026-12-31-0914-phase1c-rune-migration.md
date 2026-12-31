# Phase 1c: GPUI → Rune 移行計画

## 1. Goal（目標）

`acpit-app` の GUI フレームワークを GPUI から [Rune](https://github.com/anomalyco/rune) に完全移行し、既存機能を維持しながら Rune ネイティブなデスクトップ UI を実現する。

## 2. Background（背景）

Phase 1b では Markion v0.8.3 をベースに GUI を構築した。現在は Markion のパッチ済み GPUI に依存している。

今回の移行では、Markion 由来の有用なロジックを維持しながら、GUI フレームワークへの依存を置き換える。

### 現状の調査結果

| 項目 | 現状 |
|---|---|
| GUI | GPUI 0.3.0 + Markion patches |
| GUI 実装規模 | 約3,474行（テストの一部を含む） |
| 移行対象 | `crates/app` |
| バックエンド | `WorkspaceClient` + Tokio |
| Markdown | pulldown-cmark + syntect |
| Terminal | alacritty_terminal |
| Rust | 1.101.0 / Edition 2024 |
| ターゲット | x86_64-pc-windows-gnu |

### Rune の事前調査

Rune の最新 `dev` ソースを取得し、主要な API・サンプル・依存関係を確認済み。

| 項目 | 調査結果 |
|---|---|
| 固定候補リビジョン | `2a85f95ec735d3b15c09b5d5226244d701a1394f` |
| Rust MSRV | 1.99 |
| UI | `rune` + `rune-kit` |
| レイアウト | Flexbox / Grid |
| アニメーション | Spring-based motion |
| コンポーネント | Shell、Tree、Tab Strip、Diff、Rich Editor などのサンプルあり |
| テスト | Headless PNG、Element Tree、Script、Runtime |
| Windows GNU | 必要な `dlltool`、`as` は導入済み。実ビルドは未検証 |

Rune はプレリリースのため、API の安定性と Windows GNU での動作を最初に検証する。

### 移行後のアーキテクチャ

```text
acpit-app
├── Rune Application
│   ├── AppState
│   ├── Actions / Events
│   └── Runtime Bridge
│
├── UI (rune + rune-kit)
│   ├── Workspace Shell
│   ├── Explorer
│   ├── Editor
│   ├── Markdown Preview
│   ├── Git Panel
│   ├── Terminal
│   └── Settings
│
├── Framework-independent Models
│   ├── Document
│   ├── Markdown
│   ├── Terminal Grid
│   └── Workspace Session
│
└── WorkspaceClient
        │
        ▼
    acpit-transport
        │
        ▼
    acpit-host-core
```

### 設計原則

- GUI の変更を原則 `crates/app` 内に限定する。
- `WorkspaceClient` を唯一のワークスペース操作経路とする。
- UI 状態とドメインロジックを分離する。
- Rune の宣言的なビュー構築を採用する。
- 標準コンポーネントは `rune-kit` を優先する。
- フレーム処理中にファイル I/O やブロッキング処理を行わない。
- アイドル状態で不要な再描画を発生させない。
- GPUI の互換レイヤーを恒久的に残さない。

### スコープ外

- WSL / SSH 対応
- プロトコルの再設計
- CLI の変更
- 新規ファイル管理機能
- AI 機能
- モバイル・Web 対応
- GPUI と Rune の恒久的な併用
- 既存 UI のピクセル単位での再現

---

## 3. Approach（実装手順）

### Phase 1c-1 — Rune 基盤と実現性検証

**目的:** 本格的な移行前に技術的リスクを解消する。

- [ ] 現在の GPUI 版の動作・テスト結果・画面を記録する。
- [ ] 既存の未コミット Cargo.toml 変更を引き継ぐ。
- [ ] `rune` と `rune-kit` を workspace dependencies に登録する。
- [ ] 両依存を同一 Git URL・コミット SHA に固定する。
- [ ] Rune の必要な feature を調査する。
- [ ] 一時的な最小 Rune アプリを構築する。
- [ ] Windows GNU でビルド・起動・描画を確認する。
- [ ] 日本語フォント、IME、クリップボードを検証する。
- [ ] Tokio と Rune のイベント連携を検証する。
- [ ] Headless PNG / Tree / Script を検証する。
- [ ] ウィンドウ終了の保留・キャンセルを検証する。

参照サンプル：

- `examples/hello`
- `examples/kit-gallery`
- `examples/background`
- `examples/rich-clipboard`
- `crates/rune-kit/examples/shell.rs`

**完了条件:** Windows GNU で基本的な GUI、テキスト入力、非同期イベント連携が成立する。重大な互換性問題があれば、この段階で解決方針を確定する。

### Phase 1c-2 — UI 非依存ロジックの分離

**目的:** GPUI 型とアプリケーション固有ロジックの結合を解消する。

| 既存モジュール | 移行方針 |
|---|---|
| `workspace.rs` | 接続・終了・競合判定を維持 |
| `app.rs` | 状態管理とビュー構築を分離 |
| `app/documents.rs` | ドキュメント状態・保存処理を抽出 |
| `app/explorer.rs` | ツリー状態と描画を分離 |
| `app/git.rs` | Git 操作と表示を分離 |
| `editor.rs` | 編集ロジックと GPUI 入力処理を分離 |
| `markdown.rs` | パーサーとレンダラーを分離 |
| `terminal.rs` | PTY・ANSI 解析とグリッド描画を分離 |
| `theme.rs` | Rune 用テーマへ変換 |
| `icons.rs` | Rune 対応のアイコン管理へ移行 |

- [ ] GPUI に依存しない状態型を抽出する。
- [ ] 非同期処理の結果をイベントとして表現する。
- [ ] 既存ロジックの回帰テストを整備する。
- [ ] 不要な抽象化や独自 GUI フレームワークの構築を避ける。

**完了条件:** 主要なドメインロジックを GUI ランタイムなしでテストできる。

### Phase 1c-3 — Rune Application Runtime

**目的:** アプリケーションの起動・状態管理・非同期イベント処理を Rune に置き換える。

- [ ] Rune のアプリケーションエントリーポイントを実装する。
- [ ] `AppState` を中心とした状態管理を構築する。
- [ ] Rune と Tokio 間のイベントブリッジを実装する。
- [ ] 初回描画後にワークスペース接続を開始する。
- [ ] コマンドライン引数からのフォルダ指定を維持する。
- [ ] ファイル監視イベントを UI に反映する。
- [ ] ワークスペース切り替え時の古い非同期結果を破棄する。
- [ ] 接続・切り替え・終了処理を明示的な状態遷移で管理する。
- [ ] 未保存確認・実行中処理・シャットダウンを統合する。

```text
Rune UI
   │ Action
   ▼
Application State
   │ Command
   ▼
Tokio Runtime
   │
WorkspaceClient
   │ Event
   ▼
Application State → Rune View
```

**完了条件:** Rune 版からフォルダを開き、安全に切り替え・終了できる。

### Phase 1c-4 — Workspace Shell とデザインシステム

**目的:** 既存レイアウトを維持しながら Rune ネイティブな操作感を実現する。

```text
┌────────────────────────────────────────────────────┐
│ Toolbar                                   Settings │
├──────────────┬─────────────────────────────────────┤
│              │ Tabs                                │
│ Explorer     ├──────────────────┬──────────────────┤
│              │                  │                  │
│ Git          │ Editor           │ Markdown Preview │
│              │                  │                  │
│              ├──────────────────┴──────────────────┤
│              │ Terminal                            │
├──────────────┴─────────────────────────────────────┤
│ Status Bar                                         │
└────────────────────────────────────────────────────┘
```

- [ ] `rune-kit` の Shell / Sidebar / SplitView を評価・採用する。
- [ ] Toolbar、Tab Bar、Status Bar を実装する。
- [ ] パネルの表示切り替え・リサイズを実装する。
- [ ] System / Paper / Ink テーマを移植する。
- [ ] カラー、余白、角丸、フォントをデザイントークン化する。
- [ ] アイコンと既存ライセンスを維持する。
- [ ] 通知・確認ダイアログ・設定画面を実装する。
- [ ] キーボードショートカットとフォーカス管理を実装する。
- [ ] パネル開閉などに Rune の Motion を適用する。

**完了条件:** 主要な画面構成と操作導線が完成し、ライト・ダーク双方でレイアウトが成立する。

### Phase 1c-5 — Explorer とドキュメント管理

- [ ] ディレクトリツリーを Rune へ移植する。
- [ ] 大規模ツリーの仮想化を導入する。
- [ ] ファイルの読み込み・タブ管理を移植する。
- [ ] 未保存状態の表示を実装する。
- [ ] 保存・上書き確認を実装する。
- [ ] ファイル監視と外部変更の反映を実装する。
- [ ] 編集中の外部変更による競合を保護する。
- [ ] タブ・フォルダ・アプリ終了時の破棄確認を実装する。

**完了条件:** 既存のファイル操作とデータ保護の挙動を維持する。

### Phase 1c-6 — Editor

**最重要技術リスクの一つ。**

Rune のテキスト編集機能を優先して評価し、既存機能を満たせない部分のみ独自実装する。

- [ ] Rune の `TextEdit`、`rune-edit`、Rich Editor サンプルを評価する。
- [ ] タブ単位の編集状態を実装する。
- [ ] 複数行編集・選択・カーソル移動を実装する。
- [ ] Undo / Redo を移植する。
- [ ] コピー・切り取り・貼り付けを実装する。
- [ ] UTF-8 / UTF-16 境界処理を検証する。
- [ ] 日本語 IME の変換中表示・確定・キャンセルを検証する。
- [ ] 絵文字・結合文字・サロゲートペアを検証する。
- [ ] スクロールとカーソル追従を実装する。
- [ ] フォント設定を反映する。

**完了条件:** 既存エディタの機能と Unicode 入力の正しさを維持する。

### Phase 1c-7 — Markdown Preview

- [ ] `pulldown-cmark` による解析処理を再利用する。
- [ ] 既存の Markdown 表現を Rune の要素ツリーに変換する。
- [ ] `syntect` によるコードハイライトを維持する。
- [ ] 画像・リンク・表など既存の表示機能を移植する。
- [ ] 画像取得は `WorkspaceClient` 経由を維持する。
- [ ] 編集内容に応じたプレビュー更新を実装する。
- [ ] 重い解析を UI スレッドから分離する。
- [ ] 不要な再解析・再描画を抑制する。

**完了条件:** Markdown ファイルの編集・分割プレビューが既存仕様どおり動作する。

### Phase 1c-8 — Git Panel

- [ ] Git Status 一覧を移植する。
- [ ] Diff 表示に `rune-kit` の Diff コンポーネントを評価する。
- [ ] Stage / Unstage を移植する。
- [ ] コミットメッセージ入力を実装する。
- [ ] Commit staged を移植する。
- [ ] 実行中表示・多重実行防止・エラー表示を実装する。
- [ ] Git 操作中のワークスペース切り替えと終了を保護する。

**完了条件:** GUI から既存の Git ワークフローを完結できる。

### Phase 1c-9 — Terminal

**Editor と並ぶ重点検証対象。**

`alacritty_terminal` と既存の PTY 管理は維持し、描画・入力部分を Rune に置き換える。

- [ ] Rune の `terminal-grid` feature と描画 API を評価する。
- [ ] ANSI 解析・端末状態管理を再利用する。
- [ ] 等幅グリッド、文字色、背景色、カーソルを描画する。
- [ ] 全角文字・結合文字を検証する。
- [ ] キーボード入力・貼り付け・スクロールを移植する。
- [ ] パネルサイズから行・列を計算し PTY に通知する。
- [ ] 複数ターミナルの追加・切り替え・終了を移植する。
- [ ] 大量出力時のイベント集約と描画負荷を検証する。
- [ ] ワークスペース切り替え時の PTY 回収を確認する。

**完了条件:** Windows 上で複数のシェルを安定して操作し、終了時にリソースを回収できる。

### Phase 1c-10 — GPUI 完全撤去

- [ ] `gpui`、`gpui_platform` の直接依存を削除する。
- [ ] ルートの GPUI 関連 `[patch.crates-io]` を削除する。
- [ ] GPUI 固有の型・マクロ・イベント処理を削除する。
- [ ] 一時的な移行用エントリーポイントを削除する。
- [ ] `Cargo.lock` を整理する。
- [ ] `cargo tree` で GPUI 依存の消滅を確認する。
- [ ] GPUI 専用の `GPUI_FXC_PATH` 設定を整理する。ローカルの未追跡設定は無断削除しない。
- [ ] 使用中の Markion・Lucide 資産とライセンスは保持する。
- [ ] Rune のライセンスと配布要件を確認する。

**完了条件:** GPUI と Markion の vendored GPUI が依存グラフに存在しない。

### Phase 1c-11 — テスト・品質保証

#### 自動テスト

- [ ] 既存のロジックテストを維持する。
- [ ] Rune `Runtime` を利用した UI 操作テストを追加する。
- [ ] フォーカス、ショートカット、ダイアログを検証する。
- [ ] Headless スナップショットを取得する。
- [ ] Element Tree とアクセシビリティ情報を検証する。
- [ ] Script による主要操作の回帰テストを追加する。

#### 画面検証

| シナリオ | PNG | Tree | Script |
|---|:---:|:---:|:---:|
| 初期画面 | ✓ | ✓ | ✓ |
| Explorer | ✓ | ✓ | ✓ |
| Editor | ✓ | ✓ | ✓ |
| Markdown Preview | ✓ | ✓ | ✓ |
| Git Diff | ✓ | ✓ | ✓ |
| Terminal | ✓ | ✓ | ✓ |
| Settings | ✓ | ✓ | ✓ |
| 未保存確認 | ✓ | ✓ | ✓ |
| ダークテーマ | ✓ | ✓ | — |
| パネルリサイズ | ✓ | ✓ | ✓ |

#### 実機検証

- [ ] Windows GNU での起動・終了
- [ ] 日本語 IME
- [ ] OS クリップボード
- [ ] ネイティブフォルダ選択
- [ ] 高 DPI・ウィンドウリサイズ
- [ ] 実際の Git リポジトリ操作
- [ ] ConPTY によるターミナル操作
- [ ] アイドル時の CPU 使用率・再描画
- [ ] Linux / macOS のビルド互換性確認

#### Workspace 検証

`AGENTS.md` の指定順で実行し、失敗時は修正後に先頭から再実行する。

```bash
cargo check -q
cargo test -q
cargo clippy -q --fix --allow-dirty
cargo clippy -q -- -D warnings
cargo +nightly fmt
```

### Phase 1c-12 — ドキュメント更新

- [ ] `docs/00_general.md` の GUI 技術スタックを更新する。
- [ ] `docs/04_ui_integration.md` を Rune ベースに更新する。
- [ ] `docs/01`〜`03` の関連記述との整合性を確認する。
- [ ] README のビルド・起動手順を更新する。
- [ ] GPUI 固有のビルド要件を削除する。
- [ ] Rune のリビジョン更新方法を記載する。
- [ ] Headless UI テスト手順を記載する。
- [ ] 配布時のライセンス情報を更新する。

---

## 4. Trade-offs（設計判断）

| 判断 | 採用 | 不採用 | 理由 |
|---|---|---|---|
| 移行方法 | 段階的移行 | 全面一括書き換え | 回帰リスクを限定 |
| 最終構成 | Rune のみ | 複数 GUI 対応 | 保守負担を抑制 |
| UI デザイン | Rune ネイティブ | GPUI 完全再現 | Rune の利点を活用 |
| UI 部品 | rune-kit 優先 | 全部独自実装 | 実装・保守コスト削減 |
| Editor | Rune 標準機能を優先評価 | 既存描画の逐語移植 | IME・入力処理の保守性 |
| Markdown | 既存パーサー維持 | 全面置換 | 表示仕様の回帰防止 |
| Terminal | alacritty_terminal 維持 | 独自 ANSI 実装 | 端末互換性 |
| 非同期処理 | Tokio 維持 | ランタイム全面変更 | transport との整合性 |
| Rune 依存 | Git SHA 固定 | dev 追従 | ビルド再現性 |
| テスト | Headless + 実機 | 実機のみ | 自動回帰検出 |

### リスク管理

| リスク | 重要度 | 対策 |
|---|---|---|
| Windows GNU ビルド互換性 | 高 | Phase 1c-1 で先行検証 |
| 日本語 IME | 高 | 最小アプリで先行検証 |
| Terminal 描画性能 | 高 | 専用描画 API の評価と出力集約 |
| Rune の API 変更 | 高 | Git SHA 固定 |
| 未保存データの消失 | 高 | 状態遷移と回帰テスト |
| Tokio とのイベント連携 | 高 | 初期段階で実証 |
| バイナリサイズ・ビルド時間 | 中 | 不要 feature の削減 |
| UI の視覚的回帰 | 中 | Headless PNG 検証 |
| クロスプラットフォーム互換性 | 中 | OS 固有処理の局所化 |

### マイルストーン

```text
1c-1   技術検証
  │
1c-2   ロジック分離
  │
1c-3   Application Runtime
  │
1c-4   Workspace Shell
  │
1c-5   Explorer / Documents
  │
  ├── 1c-6 Editor ── 1c-7 Markdown
  ├── 1c-8 Git
  └── 1c-9 Terminal
          │
1c-10  GPUI 撤去
  │
1c-11  品質保証
  │
1c-12  ドキュメント
```

---

## 5. Open questions（未確定事項）

以下は方針決定を待つ事項ではなく、実装時にソース調査・実証で確定する技術項目。

- Rune の Windows GNU 実ビルド・GPU 描画の可否
- Rune の標準テキスト入力で既存エディタ要件を満たせるか
- `terminal-grid` が既存の Alacritty グリッド描画に利用できるか
- Tokio から Rune への最適なイベント通知方式
- Rune の最小 feature セット
- ネイティブフォルダ選択・終了確認 API の適合性
- Rune CLI とアプリ側のコマンドライン引数の共存方法

### 最終受け入れ条件（Definition of Done）

- [ ] GPUI 関連依存が完全に撤去されている。
- [ ] Rune 依存が検証済みコミットに固定されている。
- [ ] 既存 GUI 機能がすべて利用できる。
- [ ] Windows GNU で正常に動作する。
- [ ] 日本語 IME が正常に動作する。
- [ ] `WorkspaceClient` のアーキテクチャ境界が維持されている。
- [ ] 未保存データ保護とリソース回収が正常に動作する。
- [ ] Headless UI 回帰テストが整備されている。
- [ ] Workspace の全検証が成功する。
- [ ] ドキュメントとライセンス情報が更新されている。

---

## 6. Next step（次のアクション）

**Phase 1c-1: Rune 基盤と実現性検証** から開始する。

既存 GPUI 版を動作可能な状態で維持しながら、固定リビジョンの Rune による最小アプリを構築し、Windows GNU、IME、Tokio、Headless 検証を先行する。

技術的な成立性を確認してから本格移行に進む。
