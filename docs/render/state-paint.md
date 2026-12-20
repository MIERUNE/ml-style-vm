# feature-state / global-state の評価コストと無効化（#112 向け）

2026-12-20 調査中。ml2drender `feat/state-overrides`（#112, `3747378`）と ml-style-vm `de3cd8d` を対象。
VM 側の設計と計測は [state-invalidation.md](../issues/state-invalidation.md) と
[state-update.md](../measurements/state-update.md) を参照。

## 現状（#112 のソースで確認）

- **feature-state は描画のたびに全地物で評価される。** `render/line.rs` などは
  バケットにレイアウトだけを持ち、ペイントは描画時に `ctx.paint(layer, name, f, tile)` で
  地物ごとに評価する。`ctx.feature_state(layer, f)` が ID から状態を引く。
  GL JS のように「変更 ID の頂点範囲だけ更新」ではなく、フレームごとに全地物を再評価する。
- **ml-style-vm では feature-state を読む式はすべて木インタプリタで走る。**
  hover 型の `case` で 3 プロパティを評価すると、同じ式をコンパイル経路で評価した場合の
  8〜10 倍（約 245 ns 対 29 ns／地物、ネイティブ arm64）。
- したがって ml2drender では、feature-state を使うオーバーレイレイヤーが
  **毎フレーム・全地物で**インタプリタのコストを払う。GL JS（タイル読み込み時と一括更新時のみ）より影響が大きい。
- **`set_global_state` は全ソースのバケットを捨てる**（`lib.rs:734`）。
  ペイントだけが読むキーの変更でも、フィルタ・レイアウトのやり直し（テッセレーション含む）が起きる。
  GL JS は `findGlobalStateRefs` でキーをレイアウト／ペイント／可視性に分け、
  レイアウトかフィルタが読むキーのときだけソースを再読み込みする。
- `set_feature_state` はバケットを捨てない（ペイントは描画時評価のため不要）。正しい。

## 提案（優先順）

1. **VM 側で feature-state 読み取りをコンパイルする**（ml-style-vm の作業）。
   ml2drender は変更不要で、公開 API も増えない。試作（[patch](../measurements/feature-state-compile.patch)）で
   ステートフルなペイント 3 プロパティの評価が約 245 → 118 ns／地物（ネイティブで約 2 倍速）、
   Wasm では式 1 つあたり 1.5〜3.2 倍速。ブランチ `perf/compile-feature-state` で PR 化。
   状態に依存しない式との差（約 4 倍）が残るのは、地物ごとに状態が変わるため
   スキャン単位・辞書単位のメモ化が使えないことが主因
   （[プロファイル](../measurements/state-update.md#where-the-remaining-time-goes)）。
2. **VM に `global_state_keys` を追加し、ml2drender はキー単位で無効化する。**
   変更キーを filter／layout が読むレイヤーのバケットだけ捨て、ペイントだけが読む場合は
   バケットを保持する。GL JS と同じ 3 分類。
3. 変更 ID 単位のバッチ更新 API は、ml2drender の描画時評価モデルでは使い道がない。
   GL JS 型の頂点配列を持つホスト向けに後回しでよい。
