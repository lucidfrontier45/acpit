# Phase 1b: Markion ベース UI 統合 — 実装計画

## 1. Goal（目標）

Markion v0.8.3 の UI を選択的に移植し、`LocalWorkspaceClient` を通じてローカル環境で編集・ファイル管理・Git・ターミナルが利用できるデスクトップアプリを完成させる。

## 2. Background（背景）

Phase 1a でローカルバックエンドとヘッドレス CLI は実装済み。Phase 1b ではその上に GUI を構築する。[Markion v0.8.3](https://github.com/willmove/markion/tree/v0.8.3) の必要なモジュールと vendored GPUI を利用する。

```text
acpit-app (GPUI)
├── Workspace
├── Editor / Preview
├── File Explorer
├── Git Panel
├── Terminal
└── Settings
         │
         ▼
  WorkspaceClient
         │
         ▼
  LocalWorkspaceClient
         │
         ▼
     host-core
         │
         ▼
      protocol
```

### 設計原則

- UI は WorkspaceClient 経由でホスト操作を行い、host-core やワークスペースのファイル・Git・PTY を直接操作しない。
- 既存 CLI の動作と Rust 1.100+ / Edition 2024 を維持する。
- Windows GNU を必須検証環境とする。OS 固有処理は隔離し、既存の移植性を維持する。不要な抽象化は行わない。
- 各サブフェーズ完了時にビルド可能な状態を維持する。

### 対象外

ACP エージェント統合、AI チャット UI、Remote Bridge、WSL・SSH 接続、Linux・macOS 実機検証、インストーラー・自動更新機能。

## 3. Approach（実装手順）

### Phase 1b-1 — Markion 調査・移植設計

- [ ] Markion v0.8.3 のソースを取得
- [ ] Cargo workspace・依存関係を調査
- [ ] vendored GPUI の構成と独自修正を調査
- [ ] エディタ・レンダラ・テーマの依存関係を整理
- [ ] ファイルシステムへの直接アクセス箇所を特定
- [ ] ライセンス・著作権表示・再配布条件を確認
- [ ] 移植対象・除外対象・書き換え対象を確定
- [ ] 調査結果に基づいて後続フェーズの詳細を更新

**完了条件:** 移植対象と依存関係が明確になり、移植可能性を判断できる。

### Phase 1b-2 — GPUI ビルド基盤

- [ ] vendored GPUI を導入
- [ ] Windows GNU 向け依存関係を解決
- [ ] 必要なビルド設定を追加
- [ ] `crates/app` を作成
- [ ] 最小構成の GPUI ウィンドウを実装
- [ ] 起動・描画・終了を確認
- [ ] 既存 CLI の回帰確認

**完了条件:** Windows GNU で空の GPUI アプリがビルド・起動・正常終了できる。成立しない場合は後続の移植を開始する前に方針を再検討する。

### Phase 1b-3 — アプリケーション基盤・共通 UI

- [ ] Markion のテーマ・カラー・タイポグラフィを移植
- [ ] アイコン・アセットを移植
- [ ] キーバインド・アクション管理を移植
- [ ] ウィンドウレイアウトを構築
- [ ] サイドバー・メイン領域・下部パネルを実装
- [ ] タブ管理基盤を実装
- [ ] ステータスバーを実装
- [ ] 通知・エラー表示基盤を実装
- [ ] GPUI と非同期処理の連携基盤を構築

**完了条件:** Markion ベースの外観と基本操作を持つアプリが起動する。

### Phase 1b-4 — WorkspaceClient 統合

- [ ] `LocalWorkspaceClient` を接続
- [ ] ワークスペース状態管理を実装
- [ ] ローカルフォルダ選択を実装
- [ ] ワークスペース切り替えを実装
- [ ] ファイル変更イベントの購読基盤を構築
- [ ] 接続状態とエラー表示を実装
- [ ] 非同期タスクのキャンセル・終了処理を実装
- [ ] 切り替え時に旧クライアントの `shutdown` を待機

**完了条件:** 任意のローカルフォルダを開き、安全に切り替えられる。

### Phase 1b-5 — ファイルエクスプローラー

- [ ] ファイルツリー UI を実装
- [ ] ディレクトリの遅延読み込みを実装
- [ ] 展開・折りたたみを実装
- [ ] ファイル選択・オープンを実装
- [ ] ファイル変更イベントを反映
- [ ] 読み込み中・空ディレクトリ・エラー状態を表示
- [ ] ファイル操作の対応範囲を既存 API と照合

**完了条件:** ローカルワークスペースをツリー表示し、外部変更を反映できる。

### Phase 1b-6 — エディタ移植

- [ ] Markion のエディタコアを移植
- [ ] テキスト編集・選択・カーソル操作を移植
- [ ] Undo / Redo を移植
- [ ] 日本語 IME 入力を確認
- [ ] ファイル読み込みを `WorkspaceClient` に接続
- [ ] ファイル保存を `WorkspaceClient` に接続
- [ ] 複数ファイルのタブ編集を実装
- [ ] 未保存状態を管理
- [ ] 未保存ファイルを閉じる際の確認を実装

**完了条件:** ファイルツリーからファイルを開き、編集・保存・再読み込みできる。

### Phase 1b-7 — Markdown プレビュー

- [ ] Markion の Markdown レンダラを移植
- [ ] リッチプレビューを実装
- [ ] 編集内容をプレビューへ反映
- [ ] コードブロック・シンタックスハイライトを移植
- [ ] テーブル・リンク・画像表示を移植
- [ ] 相対パス画像を `read_binary_file` で取得
- [ ] 画像キャッシュを実装
- [ ] 読み込み失敗時のフォールバックを実装

**完了条件:** Markdown の編集・プレビュー・ローカル相対パス画像表示が動作する。

### Phase 1b-8 — 外部変更・競合管理

- [ ] `subscribe_fs()` をエディタと連携
- [ ] 未編集ファイルの自動再読み込みを実装
- [ ] 未保存ファイルの競合バナーを実装
- [ ] 自身の保存に伴うイベントを適切に処理
- [ ] 外部削除・変更を処理
- [ ] イベント欠落時の全体再同期を実装
- [ ] 画像キャッシュの無効化を実装

**完了条件:** 外部変更によって未保存の編集内容が失われない。

### Phase 1b-9 — Git 統合

- [ ] Git パネルを実装
- [ ] Git status を表示
- [ ] ファイルツリーに Git バッジを表示
- [ ] Diff ビューを実装
- [ ] Stage / Unstage を実装
- [ ] Commit を実装
- [ ] ファイル変更時のデバウンス付き自動更新を実装
- [ ] 非 Git ディレクトリに対応
- [ ] ワークスペース範囲外の変更を保護
- [ ] Conflict・失敗時のエラー表示を実装

**完了条件:** GUI 上で変更確認からコミットまで完結できる。

### Phase 1b-10 — 統合ターミナル

- [ ] `alacritty_terminal` の互換性を確認・導入
- [ ] GPUI ターミナル描画を実装
- [ ] `TerminalSession` を接続
- [ ] キーボード入力・貼り付けを実装
- [ ] ANSI エスケープシーケンスを処理
- [ ] カーソル位置応答を実装
- [ ] PTY リサイズを実装
- [ ] スクロールバックを実装
- [ ] 複数ターミナルタブを実装
- [ ] Exit・Timeout 状態を表示
- [ ] タブ終了時のセッション解放を実装

**完了条件:** GUI 内で複数のシェルを操作でき、終了後に子プロセスが残らない。

### Phase 1b-11 — 設定・操作性・ライフサイクル

- [ ] テーマ設定を統合
- [ ] フォント設定を統合
- [ ] キーボードショートカットを整理
- [ ] パネルサイズ変更を実装
- [ ] フォーカス移動を整理
- [ ] ワークスペース切り替え時の未保存確認を実装
- [ ] ウィンドウ終了時の未保存確認を実装
- [ ] Watcher・PTY・非同期タスクの終了を保証

**完了条件:** 日常的な編集作業に必要な操作と安全な終了処理が揃う。

### Phase 1b-12 — 統合テスト・完成判定

- [ ] UI 状態管理の自動テスト
- [ ] WorkspaceClient 連携テスト
- [ ] ファイル変更・競合テスト
- [ ] Git 操作テスト
- [ ] ターミナルライフサイクルテスト
- [ ] Windows GNU 実機スモークテスト
- [ ] 既存 CLI の回帰テスト
- [ ] ドキュメント `docs/00`〜`04` の同期
- [ ] ビルド手順・起動手順を更新
- [ ] 全完了条件を確認

**完了条件:** Phase 1b の全機能が Windows GNU 環境で動作し、既存の Phase 1a 機能に回帰がない。

## 4. 想定ディレクトリ構成

アプリ部分は以下の構成とする。vendor/gpui は Markion の同名ディレクトリを
固定 Git リビジョンから Cargo で参照し、第三者ソースを改変・再ライセンスしない。

```text
acpit/
├── Cargo.toml
├── crates/
│   ├── protocol/
│   ├── host-core/
│   ├── transport/
│   ├── acpit/
│   └── app/
│       ├── Cargo.toml
│       ├── assets/
│       └── src/
│           ├── main.rs
│           ├── app.rs
│           ├── workspace.rs
│           ├── workspace/
│           ├── editor.rs
│           ├── editor/
│           ├── markdown.rs
│           ├── markdown/
│           ├── explorer.rs
│           ├── explorer/
│           ├── git.rs
│           ├── git/
│           ├── terminal.rs
│           ├── terminal/
│           ├── theme.rs
│           ├── settings.rs
│           └── tests.rs
├── vendor/
│   └── gpui/
└── docs/
```

## 5. 検証方針

Rust ソース変更後は AGENTS.md に従い以下を順番に実行する。失敗時は修正後、最初から再実行する。

```bash
cargo check -q
cargo test -q
cargo clippy -q --fix --allow-dirty
cargo clippy -q -- -D warnings
cargo +nightly fmt
```

### 最終受け入れシナリオ

| # | シナリオ | 合格条件 |
|---|---|---|
| 1 | アプリ起動 | ウィンドウが正常表示される |
| 2 | フォルダを開く | ファイルツリーが表示される |
| 3 | Markdown 編集 | 日本語入力・編集・保存ができる |
| 4 | プレビュー | 相対パス画像を含め正常描画される |
| 5 | 外部変更 | 未編集ファイルが自動更新される |
| 6 | 編集競合 | 未保存内容が保護される |
| 7 | Git 操作 | Diff・Stage・Unstage・Commit が動作する |
| 8 | ターミナル | 複数タブでコマンドを実行できる |
| 9 | ワークスペース切り替え | 旧セッションが解放される |
| 10 | アプリ終了 | Watcher・PTY・子プロセスが残らない |
| 11 | CLI 回帰 | Phase 1a の既存機能が動作する |

## 6. Trade-offs（設計上の選択）

| 選択 | 採用理由 | 不採用案 |
|---|---|---|
| 選択的移植 | 不要な依存関係を抑える | Markion 全体のコピー |
| vendored GPUI | 移植元との互換性を優先 | 最新 GPUI への即時更新 |
| WorkspaceClient 経由 | 将来のリモート対応を維持 | UI から直接 FS 操作 |
| ネイティブターミナル | GPUI との統合を優先 | WebView + xterm.js |
| Windows GNU 優先 | 初期検証範囲を限定 | 全 OS 同時対応 |
| 段階的移植 | 問題の切り分けと回帰防止 | 一括移植 |

## 7. Open questions（調査で解決する事項）

### Phase 1b-1 調査結果と後続フェーズへの反映

調査元: [Markion v0.8.3](https://github.com/willmove/markion/tree/3155bde80ec6a083e502950af6c5bac2fa6a3791)
（3155bde80ec6a083e502950af6c5bac2fa6a3791）。Edition 2024、アプリの MSRV は 1.100.1。
ルートがアプリ、crates/* が Typune 由来のライブラリ。ルート自体には依存しない。

- **1b-2**: vendor/gpui/MARKION_PATCH.md 記載の Apache-2.0 版 0.3.0 を使う。
  gpui（IME 座標・ズーム・クリップボード）、gpui_platform_windows（D3D11、
  フレーム要求・CF_HTML）、linux/macOS バックエンドと gpui_renderer_wgpu を
  crates.io の同名依存に上書きし、gpui_platform は公開版を使う。
  各 LICENSE-APACHE・変更記録を保持し、配布時に同梱する。外部依存はビルドするが
  workspace の fmt/test 対象にはしない。MSVC 専用 cc 修正は採用しない。
  Windows GNU の実ビルド・描画をゲートとし、1.101 での成功を 1.100 の証明としない。
- **1b-3/11**: src/model.rs の ThemeDefinition/ThemeFonts と src/app/mod.rs の
  ThemePalette、src/ui/icon.rs の AssetSource 方式を抽出。移植時は Willmove の
  MIT LICENSE (2026) と assets/icons/ui/LICENSE.lucide（ISC、Feather 部分 MIT）
  を保存・同梱。ロゴ、AI、公開・変換、更新、数式フォントは取り込まない。
- **1b-4/5/8**: src/storage の直接 I/O や復旧機構を持ち込まず、list_dir、
  read_text_file、write_text_file、subscribe_fs に置換。空パス一覧・受信遅延は
  全更新。ディレクトリ作成・削除・移動 API はない。切替時は購読停止と shutdown を待つ。
- **1b-6**: src/editing.rs、text_util.rs、selection.rs の純粋処理を分離。
  src/app/editor_element.rs の EntityInputHandler は MarkionApp に結合しているので
  タブ別の編集状態に接続し直す。UTF-16 と UTF-8 の境界、IME 確定を検証する。
- **1b-7**: src/parse.rs → model::PreviewBlock → src/app/preview を対象にする。
  pulldown-cmark 0.13.4 と syntect 5 系を使用。render.rs はエクスポート用なので除外。
  preview_image.rs の canonicalize/read は相対パス検証と read_binary_file に置換。
- **1b-9**: git_panel.rs の直接読み書き・同期機能を流用せず、status/diff/stage/commit
  を使用。Unstage は未定義のため protocol・host-core・transport と契約・テストを追加する。
- **1b-10**: alacritty_terminal 0.26.0（Apache-2.0、MSRV 1.85）を候補とし、
  端末状態・ANSI 解析のみ使用。PTY は term_open、応答は既存 CursorReportResponder と照合する。

### 当初の調査項目

- Markion v0.8.3 の正確なモジュール構成
- vendored GPUI の Windows GNU ビルド可否
- Rust 1.100 との互換性
- 移植対象コード・アセットのライセンス条件
- エディタと Markion 固有機能の結合度
- 既存 WorkspaceClient API の不足箇所
- alacritty_terminal の適切なバージョン
- vendored 依存と workspace の検証範囲

## 8. Next step（次のアクション）

Phase 1b-1 から開始する。Markion v0.8.3 のソースを取得・調査し、移植対象一覧、依存関係、ビルド制約を確定する。その後 GPUI の最小起動検証へ進む。
